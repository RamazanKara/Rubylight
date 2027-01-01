# Frame Warp

[Rubylight docs](README.md) › [Picture and smoothness](README.md#picture-and-smoothness)

Frame Warp makes a camera turn show on the next refresh of the client's screen instead of a
round trip and the game's own delay later. Nightjar shifts each picture by the turn that its
own mouse, right-stick or gyro input has not reached the picture with yet. Rubylight learns, for the
running game, how far the picture moves per mouse count and per second of stick, how long the
game takes to show an input and, for a game drawn through a perspective camera, its field of
view, and tags every frame with how much input it reflects. What stays put on screen while the
camera turns (crosshair, health, minimap, the weapon) is found by the host and left unshifted.

On a test game the first Frame Warp removed nearly all of the picture's trail behind the mouse,
also at the edges of a wide field of view, for a fraction of a millisecond of the host's GPU time
a frame ([Measuring](#measuring)). Frame Warp 2, which replaced it in 6.5, has not been measured
that way yet.

## Turning it on

It is a setting in Nightjar (Video, **Frame Warp**), off by default, and needs a host that
lists it (`FrameWarpProtocol` in serverinfo). The host has no setting for it and does nothing
for Frame Warp until a client asks.

What a stream learned is kept for the next one: the host saves each game's gains, lags, stick
curve, field of view and gyro gain in `frame_warp.json` in its configuration directory, by the
app's uuid or else its name, for the 256 games streamed most recently. A later stream of that
game applies the lags at once and locks the gains as soon as recent input confirms them. A file
from before 6.5 is read and rewritten in the new format; a file that cannot be read is set aside
as `frame_warp.json.corrupt` and the game is learned afresh.

## How it works

1. [The client asks](#the-request) for Frame Warp once the stream runs.
2. [The host records the input](#input-history) it receives.
3. [It measures how far each captured picture moved](#measuring-motion).
4. [It fits that motion to the input](#gain-and-lag): a gain per axis and the game's lag.
5. [It learns the game's field of view](#field-of-view) from how the picture moves in a turn.
6. [It tags every frame](#tags-and-model) with the input it reflects, and sends the model when it
   changes.
7. [It finds the HUD](#the-hud-mask) and sends the client a mask of it.
8. [The client shifts each picture](#drawing-the-shift) by the input the picture does not show
   yet.

### The request

The client sends a request (0x5543) once the stream runs: on, the controller number whose right
stick it tracks, the widest HUD mask it takes, and the pad whose gyro turns the camera.

### Input history

The host keeps the running sums of the relative mouse motion it received, and for the tracked pad
the count of controller packets it received and their right stick, with the time each arrived.

### Measuring motion

For each capture the GPU makes a 256-pixel-wide luma thumbnail; the CPU measures how far the
content moved from the previous one (`rust/core/src/frame_warp/motion.rs`): row and column
profiles of a 3×3 grid of cells are correlated, refined to a tenth of a pixel by gradient steps,
and the median cell wins.

On Windows, Frame Warp runs its GPU passes on a separate normal-priority queue by default.
This lets the next color conversion start without waiting for analysis. Set
`frame_warp_separate_analysis = false` in the [configuration file](configuration.md#settings-outside-the-console)
to share the conversion queue. With separate queues:

- The passes keep their capture until they have read it. Its release (a display driver's ring slot,
  a capture helper's keyed texture or a pooled copy) also waits for their queue's fence, on the GPU.
- They hold one capture at a time. A capture that arrives while the last one is still being read gets
  no thumbnail, and the next measured move spans both. A stream offers each captured picture once.
- When that queue cannot be made, fails or does not finish within 500 ms, the stream shows a warning
  and the passes return to the shared queue until it ends. Work still running keeps its capture until
  the card has finished with it. Nothing waits for it on the CPU, no second queue is made meanwhile,
  and it does not keep a new conversion queue from starting.

In the synthetic 4K `conversion_beside_frame_warp` test on the RX 7900 XT, the colour conversion
after the passes took 0.08 to 0.22 ms with the separate queue instead of 0.22 to 0.55 ms sharing it.
Offering pictures faster than the passes finished left 340 of 528 without a thumbnail because one
capture is held at a time; paced at 120 or 240 Hz none were skipped. In 1920x1080x120 stream
comparisons on Windows Graphics Capture and Desktop Duplication, idle and under GPU load, off and
on had no missing pictures and no Frame Warp warning, and at most one of about 2,000 offered
pictures was skipped under load. Repeated client pictures stayed at zero except one off run with
144, accuracy was 0.81 to 0.97 with no consistent direction, input delay was 69.5 to 70.5 ms idle and
74 to 82.5 ms loaded, and the median time to first picture matched idle (within 2 ms) while being
13 to 15 ms longer under load (one on run 576 ms). The live runs were on one RX 7900 XT; other
cards and a forced stall during a real stream remain untested.

The HUD found so far ([the HUD mask](#the-hud-mask)) is left out of the profiles, since a wide
static bar would pull every vertical shift toward zero, and a picture whose textured cells are
mostly unchanged counts as standing still whatever moves in a corner of it. That mask is the one
the client holds still, so it leaves out a HUD's rim and its plain parts, and a client may ask for
none. The measurement therefore also finds what stands still itself, per thumbnail pixel: each
move should bring a pixel what its cell's shift says lay that far away, and a pixel that should
have changed by 24 luma codes in all (at most 6 from one move) and stayed within 2 is left out
with its neighbours until it changes. A sky, a horizon during a pan or the middle of a plain
panel, which a move brings more of the same, is not marked.

A profile takes the moving average out of every picture line before it averages the lines, and
drops the samples whose average would reach over a left-out pixel: otherwise rows half under a
HUD stand at another level than their neighbours, and that step, fixed on the screen, holds the
cell's shift back as the HUD itself would.

### Gain and lag

The calibrator (`calibrate.rs`) fits the moves to the input over the last four seconds: for every
lag from 0 to 200 ms, a least-squares gain per axis, and the lag that explains the most motion
wins. An axis with less than a quarter of the other's input takes the other's gain: fitted to the
slight drift of a sideways turn, it would mostly fit whatever else moves the picture that way, a
ship's roll.

It locks at 80% explained and unlocks when the last 1.2 s of input with the locked model explain
less than 50% (a menu, a cutscene, a cursor). While locked, a new fit replaces the model only
when it explains at least 3 points more of the motion, or a quarter of what the model leaves
unexplained when that is less, so the lag doesn't wander from fit to fit; otherwise the model
keeps its lag and takes the least-squares gain there, which settles as turns add up after an
early lock.

### Field of view

A game draws through a perspective camera, so a turn moves the edges of its picture farther than
the centre, twice as far at the left and right of a 90 degree field of view. The host learns the
field of view from the cells (`lens.rs`): for each move made while the player's turning was
arriving, and for each field of view from 30 to 120 degrees in steps of 2, it fits the cells'
shifts with a camera turn, a zoom about the centre (walking forward) and a roll, leaving out up
to two cells where something else moves, and keeps the squared remainder, fading over the last
few seconds of turning.

Each shift counts where its profile measured it rather than at the cell's centre: a profile
follows its slopes, a lens stretches the picture toward its edge, so an outer cell's shift is
that of a place nearer the middle (enough to read 90 degrees as 78), and a cell half under a HUD
is measured beside it. No cell costs a field of view more than a cell left out does, so a cut or
a menu opening costs them all alike.

Once 30 moves have added up, the field of view that leaves the least (between the steps, where a
parabola through the best and its neighbours is lowest) is taken if it leaves at most 75% of what
a flat picture leaves, changed for one at least 1.5 degrees away that leaves at most 98% of what
it leaves, and dropped when it leaves more than 90% of the flat picture's remainder.

With a lens, each move is read as the turn at the picture's centre from that fit, not the median
cell, so the gains are the centre's; a map or a side-scroller, which moves alike everywhere, gets
no lens and stays as before. A client whose request does not say it draws the lens (Nightjar 5.0)
is sent no focal length, and the centre's gains all the same: the median cell's, longer, would
carry the middle of its picture too far.

### Tags and model

Each frame, as its number is assigned, is tagged with the mouse sums and the pad packet count as
of its capture time less the game's lag, and how long that packet had been held (0x5545, with the
three previous frames' tags, unreliable).

The model (0x5544, reliable) goes out when it locks, unlocks, a gain changes by more than 2%, the
lag by more than 3 ms or the lens's focal length by more than 3%.

### The HUD mask

While the camera turns, the GPU compares every pixel with the same pixel in an earlier capture,
within 2/255 per channel, since games add faint noise or dither to their HUD. The earlier capture
is one the scene has moved at least a thumbnail pixel since: the previous one in a fast turn, a
few back in a slow turn at a high frame rate, which would otherwise move too little between
captures for a textured scene to change. A pixel whose value changed still counts as staying when
it differs from its right and lower neighbours as it did: the edge of a translucent HUD, grey text
over the sea, keeps its place and its contrast while its value follows the scene behind it.

A mask cell gains a point when its textured pixels (those that differ from a neighbour by more
than the tolerance) mostly stayed, and loses half when they or a quarter of all its pixels
changed. A smooth cell, a sky or fog, looks the same moved or not and keeps its score; with the
tolerance it would otherwise become HUD and hide whatever crosses it. A cell that held through
about 24 comparisons is HUD. The host joins HUD pieces up to 3% of the picture's height apart
into one region, so text found letter by letter stays in place as a whole, and grows the mask by
a cell for anti-aliased edges.

The mask is sent at the client's width or less, at most once a second when it changes (0x5546,
reliable, run-length coded). The client lays it over the whole picture: a capture of another
shape than the stream, letterboxed into it, has its grid placed where it shows, and the bars count
as HUD, so they hold still and nothing is shifted in from them. Thumbnails and gains likewise
cover only the capture's part of the picture.

### Drawing the shift

The client keeps its own sums of what it sent. For each picture it draws, as late as it can, the
shift is

```text
shift = mouse_gain * (mouse_sent - tag.mouse)
      + stick_gain * integral of curve(stick sent) from tau to now
```

where `tau` is the send time of the tagged pad packet plus how long the host had held it, clamped
to 15% of the picture (less under a lens wider than 90 degrees, whose edges stretch sooner).

The client samples the picture at `position - shift`, or, when the model has a lens, where a
camera turned by `shift / focal` shows that position: the centre moves by
`focal * tan(shift / focal)` and the edges by more, as the game itself would draw the turn
([the mapping](../client/docs/protocol/frame-warp.md#the-shift)). It samples at `position` where
the HUD mask is set or where the source lands on it, so the HUD stays in place without a second
copy beside it. The strip the shift uncovers mirrors the picture back from its edge, darkened by
up to 35% over the first 8% of the picture, so it reads as an edge rather than a smear of the
outermost pixels.

On presenters that can redraw between pictures, Nightjar samples the turn again on each
eligible refresh. With desktop V-Sync off or variable refresh active, an extra flip could
split a turn across one scan or start a refresh the next picture needs. Nightjar then shifts
only pictures it would present anyway. This also applies to “Smooth over lost frames” when
both features are enabled. With V-Sync on, redraws still leave room for the next picture.
On Android, Vulkan and PyroWave skip extra turns while drawing directly into the shared
front buffer (“Fastest, may tear”). That setting can still tear on real pictures. Mailbox
and the composited OpenGL ES path can still redraw between pictures.

If a tag is late, Nightjar estimates the reflected input for up to four
pictures. After that it stops adding input and fades the last turn to zero over about 67 ms.
It blends back to the measured turn over the same time when tags return. A jump of more than
four picture numbers between draws discards the old turn immediately. When the host updates
a locked mouse or stick gain at the same picture size, Nightjar blends that gain over about
67 ms and still uses the latest input on every draw.

## Frame Warp 2

Frame Warp 2 replaces the first Frame Warp, and it needs the current Nightjar and host together.
A host from before 6.5 lists `FrameWarpVersion` instead of `FrameWarpProtocol`: Nightjar sends it
nothing and says that Frame Warp needs the current version on the PC. An older Nightjar sees no
Frame Warp on a 6.5 host, and the host ignores the older request if one comes. Either way the
stream runs normally without Frame Warp, and the `frame_warp` settings on both sides keep their
values.

- **Faster lock and joint stick + gyro estimation.** Besides the four-second fit above, the host
  fits the gains and the lag as each move comes in (recursive least squares, forgetting old moves
  faster while the fit is poor), uses a joint 2-input stick+gyro RLS solver (`rls_joint.rs`) when
  both inputs move together so neither biases the other's gain, and fits the field of view in two
  passes (6 degree steps, then three parabola steps around the best). A game's saved prior is
  confirmed by the first turn.
- **The gyro and 3×3 rotational lens.** The pad's gyro turns the camera as the mouse and the right
  stick do: the host learns its gain per radian, which of the pad's axes is the yaw, and the gyro's
  resting offset, and tags every frame with the last gyro packet it reflects; Nightjar adds the
  gyro's turn the picture does not show yet (predicting ahead to scanout time by half a refresh,
  capped at 8 ms) and projects the combined yaw, pitch and gyro roll through an exact 3×3
  rotational homography `K · R_z(roll) · R_x(pitch) · R_y(-yaw) · K⁻¹`.
- **Per-axis confidence and pinned-cursor gating.** Every frame carries how sure the host is that
  the camera moves the picture. A cut to another scene, a move the model doesn't explain or a
  moving pointer on the host's screen (from Desktop Duplication or `rubylight-vdisplay` hardware
  cursor) drops confidence, while a hidden cursor pinned at a fixed coordinate by a game engine
  (stationary for ≥500 ms with confirmed camera turns) stops false gating and re-gates immediately
  on any 1 px move. When vertical pitch hits the game's up/down clamp while yaw still matches, the
  host sets `PITCH_CLAMPED` (bit 7 of meta `flags`) so Nightjar decays only pitch without dropping
  horizontal yaw confidence.
- **Cleaner edges and reticle anchoring.** The strip a shift uncovers samples just inside the edge,
  squeezed to a quarter with a 3-tap tangential soft blur, and darkens along a smooth curve in
  linear light for HDR PQ streams so shadows don't crush or hue-shift. A point whose source lies
  under the HUD looks up to two mask cells further back along the shift (plus one cell when
  `HUD_SOFT_EDGE` is set) before keeping its own pixel, and persistent still pixels in the central
  reticle zone are merged into the HUD mask so 1–2 px crosshairs stay anchored.

Messages: the request (0x5543, 12 bytes) and the meta (0x5549, unreliable, one per frame);
[the protocol](../client/docs/protocol/frame-warp.md#messages) has their formats.

## Motion cover

When pictures are lost, the last whole one stands still until the stream recovers. Motion cover
keeps it moving instead: the host sends how the camera moved from each picture to the next, and the
client draws the picture it holds where the one that is missing would be. It works with Frame Warp
or without it, and like it is off until a client asks (`rlMotionCover=1` at launch, then a request
on `0x5559`). See [Nightjar’s renderer and HDR requirements](../client/docs/video-and-latency.md#smooth-over-lost-frames) for the cost even on a clean link.

- **Measuring.** The host fits one homography to each pair of thumbnails: from the nine cells'
  shifts, then refined on the brightness itself (Gauss-Newton), with the HUD left out and whatever
  does not follow the camera weighed down (`frame_warp/cover.rs`). A move that explains less than
  15 % of the change counts as standing still, and a scene cut is sent as one. There is no GPU pass
  beside Frame Warp's thumbnail, and no work without a client that asked.
- **Sending.** One unreliable message goes out with each frame, before its packets: 17 bytes for
  each of the last six pictures, 110 bytes in all, about 53 kbit/s at 60 fps. A message that arrives
  fills in for the ones lost before it. The newest picture's move is usually still being measured,
  so it comes one message later.
- **Drawing.** The client learns how long after its message a picture usually appears. Only when a
  picture is later than that does it move the held one, composing the moves between the two into the
  homography the Frame Warp shaders already draw. A move that has not come yet is taken from the ones
  beside it. It stops at a scene cut, a quarter of a second after the picture it holds, or when the
  move would uncover more than a third of the picture. A picture that arrives late is moved on to
  the present as well, so the scene never jumps back.

It cannot show what the held picture does not contain: a figure that walks keeps its last pose, and
what comes into view at the edges is the edge fill. In a simulation on rendered scenes with a real
game's texture, the moved picture's likeness to the true one (SSIM) was 0.92 after two lost pictures
and 0.86 after four in a turn, where a still one had 0.54 and 0.40. Strafing gave 0.88 and 0.77
against 0.37 and 0.35. Running past near walls gained little: 0.54 and 0.40 against 0.42 and 0.37.
A small copy of each picture for the same data reached 0.45 to 0.60. None of this has been measured
on a real stream yet.

## Accuracy limits

- The shift is a camera turn: right all over the picture for a turn left or right, or up or
  down, once the field of view is learned (within 3.5 degrees from some seven seconds of
  turning in our runs; the first seconds use a narrower one or none). A turn left or right while
  the camera looks up or down also rolls the picture, which the shift leaves out: at 10 degrees of
  pitch that is most of what remains at the picture's edges. Movement (strafing) is not predicted.
- A client that does not draw the lens slides the picture by the centre's turn: right in the
  middle, too short toward the edges.
- The field of view is learned from the player's own turns, so a game that is only walked
  through, or whose picture a HUD covers in most cells, keeps the flat shift.
- A model fits the game's sensitivity as it is; in-game sensitivity changes refit within about
  four seconds. Mouse acceleration in the game makes the fit worse and may keep it unlocked.
- A HUD element that moves or fades, or a scene that changes nowhere, can leave HUD shifted or
  scene unshifted for a moment. A HUD so faint that the scene behind it shows through more than
  it does is found only in part, and the scene between HUD pieces joined into one region
  stays in place with them.
- The client's and host's sums start at the request that starts Frame Warp, and a client that
  has sent no input for 600 ms sets them equal again, so a lost count lasts until the next
  pause.

## Measuring

`rust/probes/src/look_probe.rs` is a fake mouse-look game whose response is known exactly.
Run it on a display an isolated test host captures (`--injected-only`, so only the host's moves
turn it). Give that host `mouse_mode = injection`: with the default `auto` it moves the mouse
through its virtual mouse where that driver is installed, which `--injected-only` ignores, so the
picture never turns and the model never locks. Without `--injected-only` the virtual mouse counts,
and so does a real mouse moved during the run. On the same PC stream that display at its own size
with nightjar-cli, setting
`NIGHTJAR_CLI_FRAME_WARP=<csv>` (ask for Frame Warp and log the shift each decoded picture gets)
and `NIGHTJAR_CLI_LOOK=<seed>` (a mouse-look pattern of turns and pauses). The probe's barcode
ties each logged picture to the input it shows, and `rust/release/frame_warp_accuracy.py --probe
OUT.json --client <csv>` compares each shift with the ideal one: the learned gain and lag, how
soon the model locks, and how much of the input-to-picture displacement Frame Warp removes.
With `--fov DEGREES` the probe draws its world through a perspective camera, and the script
also reports the learned field of view and what is left at the centre, over the whole picture
and at its edge (a 7 by 7 grid of points, each compared with where the turned camera shows it).

The results of these runs with the first Frame Warp, how much of the displacement it removed at
the centre and the edge, the learned fields of view and the GPU cost, are in the measurement record:
[Frame Warp](../rust/PERFORMANCE.md#november-12-frame-warp) and
[the lens](../rust/PERFORMANCE.md#november-12-frame-warp-lens).

## Wire formats

`client/protocol/core/src/frame_warp.rs` defines every message; [control messages](control-messages.md)
lists the ids, and Nightjar's [protocol document](../client/docs/protocol/frame-warp.md) gives the
full rules for other hosts. Little-endian throughout.

| Message | Bytes |
|---|---|
| Request 0x5543 | version 2, enabled 0/1, controller 0-15 or 0xFF, flags (bit 0: the client draws the lens, bit 1: the gyro turns the camera), mask max width u16, 0, 0, gyro controller, gyro axes, max offset u16 |
| Model 0x5544 | version, flags (bit 0 mouse locked, bit 1 stick locked), generation u16, picture width u16, height u16, then f32: mouse gain x, y (picture px per count), stick gain x, y (px per second of full deflection after the curve), stick dead zone, stick exponent (1 to 3 in halves), max shift x, y; lag µs u32; fit f32; focal length f32 (picture px, 0 for none; absent from hosts before it was added, and clients from before it ignore it) |
| Tags 0x5545 | version, count 1-4, model generation u16, then per tag: frame u32, mouse sum x i32, y i32, pad packet count u32, held µs u32 (0xFFFFFFFF none) |
| Mask 0x5546 | version, kind (0 none, 1 runs), generation u16, width u16, height u16, then per row LEB128 run lengths alternating clear and set, starting clear |
| Meta 0x5549 | version 2, flags, model generation u16, frame u32, camera confidence u16, HUD stability u16, gyro seq u32, gyro held µs u32, gyro gain f32 x 2, omega mrad/s i32 x 2, edge fade u8, HUD guard u8, gyro tag u16 |

## Where the code is

| Part | Code |
|---|---|
| Wire formats, stick curve | `client/protocol/core/src/frame_warp.rs`, `frame_warp_v2.rs` |
| Host history, motion, lens, calibration, gyro, confidence, tags, mask choice | `rust/core/media-policy/src/frame_warp/` |
| Host GPU thumbnail and HUD passes | `rust/windows/graphics/src/compute_frame_warp.rs`, `rust/windows/abi/src/shaders/color.hlsl` |
| Host wiring, setting and the per-game memory | `rust/host/stream/src/stream/frame_warp.rs`, `frame_warp_prior.rs`, `rust/core/config/settings.toml` (`frame_warp`) |
| Client counting and shift | `client/protocol/client/src/frame_warp.rs`, `frame_warp_v2.rs`, `gamestream/input/encoder.rs`, `gamestream/control/session.rs` |
| Desktop presenters | `client/protocol/desktop-media/src/stream/` (`frame_warp.rs`, `frame_warp_v2.rs`) |
| Android renderers | `client/app/src/main/jni/vulkan/`, `GlesUpscaler.java`, `pyrowave-renderer/` |
