# Frame generation on the device

A 60 fps stream on a 120 Hz screen shows every picture twice. Frame generation fills those refreshes: the device looks at the last two pictures, finds how each part moved and draws the newest one moved on by that much. It **predicts**. It never waits for the next picture, so a real picture is shown exactly when it would be without it. That is the one rule everything else gives way to.

It works on the decoded pictures alone: no message, no capability, no extra data, any host.

Frame Warp moves the camera with the newest input and needs the host to know the game. Frame generation moves things too (figures, cars, falling debris) and knows nothing of input. They work together, see below.

## The steps

| Step | Shared or per platform | What it does |
| --- | --- | --- |
| Luma | per platform | The newest picture's luma as R8, at one of `search_sizes` (at most 1920 on the long edge, or 1280 or 960). HDR: the top 8 bits of the code. The last four are kept |
| Search | **swappable** | Two luma pictures in, one vector per block out |
| Check | shared shader | Per 16x16 block: which parts stand still (HUD), do the vectors explain the newest picture from the one before better than holding it does, was there a cut |
| Draw | shared shader | The newest picture at `uv`, sampled at `uv - vector * phase`, HUD in place |

## What everybody agrees on

`client/protocol/engine/src/frame_gen.rs` is the contract. It has the vector's direction and unit, the sizes, when a refresh is filled and how far (`phase`), the test pictures with their score, and the choice of the search.

- **Vectors:** two floats a block, pixels of the searched picture, right and down positive. What the newest picture shows at `p` was at `p - v` in the one before. A search with its own sign, unit (quarter pixels) or block size converts before it hands them over. It hands over nothing else: no search's own confidence is trusted, the check looks at the pictures.
- **Self-test:** at the start of a stream each available search gets `test_pictures()` through the same path as real ones and is timed, luma and check included, at the size it would search at. The fastest right one of the kind the person chose is used (`choose`). A driver that lists an extension and answers nonsense falls out here, not on the screen. The log names every search with score, time and, if refused, the reason.
- **Size:** where no search is fast enough at the first of `search_sizes`, the next smaller one is tried (`try_sizes`): 1920x1080, 1280x720, 960x540. Fast enough (`fits`) is 80 % of the most for **Automatic** and for a search that stands in, so that frame generation is not on in one stream and off in the next. A search chosen by hand may take all of it. The test pictures are made smaller the same way (`test_size`) and scored in their own pixels (`score_at`). Log and overlay name the size. None fast enough: off, with a notice. Metal leaves out a size with an edge below the test pictures' 640x384: a very wide or an upright stream has its first size only.
- **Fallback:** a search that fails later is dropped for the stream and the next one that passed takes over. None left: off, with a notice. Never silently.

## The shared shaders

In `client/protocol/desktop-media/src/frame_gen/`: `passes.hlsl` (the search and the check, one compute entry point a pass), `draw.hlsl` with its twin `draw.glsl` (the draw function), and `generate.py`, which writes `<pass>.spv` and `<pass>.metal` there and `<pass>.comp` (OpenGL ES 3.1) into Android's `assets/shaders/frame_gen/`. Direct3D 11 compiles `passes.hlsl` with `cs_5_0`. Only this layout is agreed on: what happens inside a pass may change without anybody else noticing.

**Bindings,** the same for every pass:

| | HLSL, Direct3D 11 | Vulkan and `SDL_GPU` | OpenGL ES | Metal |
| --- | --- | --- | --- | --- |
| Read textures, n of them | `t0`.. , one linear clamped sampler `s0` | set 0, bindings 0.. , combined with the sampler | `sampler2D` at units 0.. | `texture(0)`.. , `sampler(0)`.. |
| The written one | `u0` | set 1, binding 0 | `image2D` at unit 0, `rgba16f` | `texture(n)` |
| Constants, 16 bytes | `b0` | set 2, binding 0 (uniform buffer) | uniform block at 0 | `buffer(0)` |

The entry point has the pass's name (`main` in OpenGL ES, `nightjar_frame_gen_<pass>` in Metal). The sampler is linear, picks the nearest mip level and clamps to the edge.

**Constants** `FrameGen`: `float2 size` (the luma's width and height), `uint level` (the search pass's mip level, else 0), `uint flags` (1: the last picture's vectors and HUD are there; 2: leave the camera to Frame Warp).

**Textures.** Everything but the luma is `RGBA16F`; row 0 is the top. `B` is `ceil(size / 16)`, `C` is `ceil(size / 8)`.

| Name | Size | Kept | What it holds |
| --- | --- | --- | --- |
| luma | `size`, `R8`, 5 mip levels, each a 2x2 mean of the one before | the last 4 | Full or limited range as the stream has it, no conversion |
| coarse a, b | `B` | no | The search's way from coarse to fine, in the top left corner |
| found | `B` | no | What a search hands over: `xy` a `Vector`, the rest 0 |
| cells | `C` | no | |
| hud | `C` | the last 2 | `x` marks the HUD, `yz` hold current and preceding mean brightness, `w` excludes cells without a usable history |
| middle | 1 x 1 | no | `xy` the camera's vector |
| filled | `B` | the last 2 | `xy` the vectors less strays, without the HUD's, `zw` the middle vector |
| errors, gate | `B` | no | `errors.w` is zero for a matching pan. `gate.z` is one if the pan matches throughout the 3×3 neighbourhood. |
| compared | 1 x 1 | read back | `x` the share of blocks that differ from the picture before by more than coding noise, `y` of those its motion explained |
| motion | `B` | the last 2 | `xy` ordinary displacement per period in fractions of the picture, `zw` the alternate displacement described below |

**Passes,** in this order, each reading what the one before wrote:

| Pass | Reads `t0`, `t1`, .. | Writes | Groups |
| --- | --- | --- | --- |
| `search`, `level` 4 | newest luma, luma before, any, last filled | coarse a | `ceil(size / 1024)` |
| `search`, 3 | the same with coarse a | coarse b | `ceil(size / 512)` |
| `search`, 2 | the same with coarse b | coarse a | `ceil(size / 256)` |
| `search`, 1 | the same with coarse a | coarse b | `ceil(size / 128)` |
| `search`, 0 | the same with coarse b | found | `ceil(size / 128)` |
| `cells` | the four lumas, the newest first | cells | `ceil(C / 2)` (more is right too, only slower) |
| `hud` | cells, last hud | hud | `ceil(C / 8)` |
| `middle` | found, hud | middle | 1 |
| `fill` | found, hud, middle | filled | `ceil(B / 8)` |
| `errors` | newest luma, luma before, filled | errors | `ceil(B / 8)` |
| `gate` | errors, filled, last filled | gate | `ceil(B / 8)` |
| `compare` | errors, gate | compared | 1 |
| `finish` | filled, gate, middle | motion | `ceil(B / 8)` |

A driver's search replaces the five `search` passes and writes `found`; from `cells` on everything is the same. The first two pictures of a stream, and after the size changed or a picture was lost, run without flag 1: bind any texture in place of the last filled and the last hud. The luma ring's missing pictures are the oldest one there is, given again. With one picture only there is nothing to draw: phase 0.

**Drawing.** The present shader includes `draw.hlsl` and samples the newest picture at `frameGenSource(uv)`, or `frameGenSource(frameWarp(q) / size)` with Frame Warp. Two rows of its constants: `frameGen` = `(phase, 0, 0, 0)` and `frameGenGrid` = `(size / (B * 16), size / (C * 8))`. Textures `motionTex` (motion) and `stillTex` (hud), sampler `motionSampler`, linear and clamped. With phase 0 nothing is read and the point stays to the bit.

SDL's Vulkan renderer and the Metal presenter do it one step earlier: they draw the predicted picture into planes like the decoder's (`moved.hlsl` on Vulkan), and everything after it, color, HDR, scaling, upscaler and Frame Warp, is the path of a decoded picture, untouched. With frame generation off nothing of it exists.

On Linux the search takes its luma by a copy of the picture's own plane. Software decoding leaves 10-bit codes in the low bits of 16, 64 times too dark for a comparison; there `low` in `moved.hlsl` draws it brighter instead.

The newest picture is read with bilinear filtering. A sharper filter (Catmull-Rom) scored worse on every clip: it also sharpens what the vectors got slightly wrong.

## Rules of the picture

From the prototype (30 to 60 fps on five games; the likeness of the predicted picture was higher than the held one's in four and equal in the menu):

1. A block moves only where the vectors explained the picture that just came clearly better than holding it.
2. The HUD stays: detail that has not moved over the last pictures while the picture around it has. Its pixels are not dragged into the scene, and the scene's vectors under it come from around it.
3. Vectors are smoothed over neighbours before drawing, so blocks have no visible edges.
4. A cut, a menu or a still picture draws the picture as it came, without the search where possible.
5. Wrong is worse than still: in doubt a part stands still.

**Searched smaller,** the limits that are pixels of the screen shrink with the picture (`scale` in `passes.hlsl`). Likeness of the predicted picture to the real one (SSIM, 30 to 60 fps, 1920x1080 clips) and the share of it that is worse than holding:

| Searched at | Game 1 | Game 2 | Game 3 | Game 4 | Game 5 |
| --- | --- | --- | --- | --- | --- |
| held, not moved | 0.705 | 0.463 | 0.983 | 0.625 | 0.751 |
| 1920x1080 | 0.715, 5.9 % | 0.568, 4.4 % | 0.984, 0.1 % | 0.675, 1.1 % | 0.956, 0.1 % |
| 1280x720 | 0.717, 6.0 % | 0.567, 4.4 % | 0.984, 0.0 % | 0.675, 1.1 % | 0.949, 0.2 % |
| 960x540 | 0.716, 6.3 % | 0.565, 4.5 % | 0.984, 0.0 % | 0.674, 1.1 % | 0.940, 0.2 % |

## Games slower than the stream

A game at 30 or 40 fps in a 60 fps stream: for Nightjar on Android the PC sends the last picture again whenever there is no new one. Taken for pictures of their own, repeats would say that nothing moves, and the next motion would be refused as a jump.

- **Known afterwards:** `compare` answers for every picture and is read back without waiting for it. `repeats::is_new` decides. On five games encoded at 30 and 80 Mbit/s at most 0.02 % of a repeat's blocks were over the noise, and at least 19 % of a new picture's in the four that move.
- **What is kept:** only new pictures. A repeat gives its place in all the rings back (`FrameGen::compared` returns false): the next picture is searched against the last new one, with that one's vectors and HUD. A platform therefore keeps two motions and draws `FrameGen::moving()`'s.
- **How far:** `phase` counts from the last new picture, in periods from new to new, and goes on over the repeat up to `MAX_PHASE`. Where a steady game's pictures come 17 and 33 ms apart in turns because 40 fps don't go into 60, the period is their mean, 25 ms. A game that is uneven itself is taken at its word.
- **A repeat's first draw** comes before the answer. It is drawn moved on when a repeat is expected (`Repeats::expects`): by the size of the frame, since a repeat takes half the bytes or less in a moving scene, else by the pattern of a steady game. It goes out when it would have anyway. On a 60 Hz screen that is all there is to do, and it makes 60 even steps of 30 fps.
- **Steps back:** none in a steady game, because the next new picture is never nearer than a whole period. In an uneven game a repeat that was not expected is drawn as it came, a small step back for one refresh. The other mistake, moving a new picture on by an old motion, looks worse, so in doubt nothing is expected.
- **A view that stops** is no repeat: one repeat more than the game lately had, or the first at all, shows the picture as it is.

A platform that does not read `compare` back says `FrameGen::motion_asked` alone and behaves as if every picture were new.

## With Frame Warp

Both know the camera. While Frame Warp's model is locked, it moves the camera and frame generation only adds what moves differently: the blocks' vectors minus the camera's (the middle one of all). With Frame Warp off or still learning, the vectors are used whole. When Motion Cover takes over, the measured camera motion can still be combined with independent object motion from the last decoded pair.

**Motion during a gap.** The draw keeps the normal phase in the scheduler. At the shader boundary, `reprojection::Plan` selects camera alone (zero), ordinary flow (up to one) or camera-relative flow (two plus the weighted phase). The last choice requires an active search with valid vectors, a known camera step into the held picture and a measured target step. Strong perspective changes in the decoded pair make the median translation unreliable. In that case the camera moves alone. The extra prediction eases out between 33 and 67 ms and remains capped at one period. The normal scheduling limits may end it earlier.

An integer pan can leave small errors in the block search. When the estimate lies within 1/32 pixel of a whole pixel on both axes and rounds to at least two pixels on one axis, `errors` checks eight staggered samples per block against the previous luma at the rounded offset. If all eight probes see one shade in both pictures while the block changes beyond coding noise, stripes can hide independent motion. When the rounded local motion disagrees with a pan on the four-pixel sampling grid, a full block can compare a different row and column using two samples already read inside the block. The extra comparison must exceed the same coding noise limit to overturn the pan match. It ignores newly exposed pixels. Where all overlapping samples in the neighbourhood match to half a luma code, `finish` zeros only the camera-relative vector.

`finish` writes both vectors into the existing motion texture. Normally `zw` holds the camera-relative vector. When flag 2 already puts that vector in `xy`, `zw` holds the full vector clamped to ±0.125, multiplied by 16 and offset by (4, 0). This keeps the layout identifiable under linear filtering. The search estimates relative depth at a boundary from differences in coherent translation or radial motion. It corrects a mixed block only when supported by neighbouring blocks on both sides. No game depth buffer or new control message is required.

The Android Vulkan and Direct3D 11 draws see both the Warp transform and the motion textures. For a newly exposed strip they check the preceding picture's overlap brightness at two points and reject HUD cells and independent motion. The previous cell's brightness can then correct the reflected edge by up to 0.1. Chroma comes from the existing edge fill. Renderers that generate planes before applying Frame Warp retain the original fill.

## Timing and cost

- A generated picture is presented through the same path as Frame Warp's repeat and gives way to a real one: if the next real picture could arrive while it is being drawn, it is left out. On a VRR screen it must not push a real picture back.
- The rules are `stream/frame_gen/timing.rs` in `nightjar-desktop-media`, shared by the desktop's presenters and tested by playing streams of many rates on many screens: no real picture may be seen later than without it. With V-Sync at twice the stream's rate they need to know when the screen refreshes (`Screen::refreshed_us`). Without that no refresh is surely free, and none is filled. A desktop may run VRR although V-Sync is chosen (KDE's "Automatic", for any full-screen window). The refreshes the display reports then keep to no grid (`timing::Rhythm`), and it counts as a VRR screen.
- **One late picture must not make all later ones late.** With every refresh in use V-Sync's queue never empties, and a generated picture that misses its refresh would put each one after it a refresh back. So on Linux the display takes the newest picture instead while pictures are generated (MAILBOX, `frame_gen_wants_newest`): a real picture replaces a generated one that still waits. A display without MAILBOX takes every picture in order: there frame generation is off for the stream.
- **One refresh behind the real picture.** A generated picture is presented exactly as long after the stream's last one as the refreshes lie apart, and the next ones likewise. So it meets the desktop as the real one did, wherever in a refresh the pictures come. Later is no good: KWin draws a picture onto the screen as soon as it is there, 9 to 12 ms before the refresh, and one that waited until the screen showed the real one took the next real one's refresh. Every second picture then came a refresh late.
- **Which refresh a present is shown at** follows from what the screen said about the last 16 pictures (Wayland, `Schedule::seen`): the desktop needs no longer than the shortest of their ways. That tells how far a generated picture is moved on, and that its refresh is not the next real one's, as early as that may come. `presenting/desktop_tests.rs` plays this against desktops that take pictures late, early or in a queue: real pictures come as soon and as evenly as without it.
- A VRR screen that follows every present has no room for a generated picture when the stream runs at half its top rate or more: it would hold the next real one back.
- The search runs once a picture, right after the real picture went out. Its cost never comes before a real picture. The desktop still has to draw that picture onto the screen, on the same chip: a search in one piece held that up by 3 ms on a Radeon 780M. So on Linux it goes to the chip in small parts, and the desktop gets its turn between two of them (`sdl_gpu::Parts`).
- **No search without a use** (`FrameGen::worth_searching`): where the screen has no refreshes between the pictures (60 in 60, 60 in 75, 120 in 120) and the PC sent none again.
- **Automatic** begins at the largest size that takes at most a fifth of a refresh at the start (1.67 ms at 120 Hz), a search chosen by hand at the largest within a quarter (2.08 ms). There is one search a picture and not one a refresh: where a draw reads a motion only once it is there, half of the time between two pictures counts instead of the refresh if that is longer, for the limits below too. A chip that is fine at 120 Hz is not off at 240. The platform works that time out once five pictures told the rate.
- These are times of a chip at its full clock, which has nothing else to do in the test. In a stream it saves power between pictures: a desktop Radeon stayed at 800 MHz of 2,600 and took 4.3 ms a picture for what it did in 1.7 ms without pauses. So the stream has another limit, whether the work is done in time.
- Off by itself, with a notice, when search, check and draw are for several seconds not done from one refresh until the draw for the next has to begin (`timing::work_us`: 5.8 ms at 120 Hz).
- Android reads the GPU's time stamps for that. A queue without them has a fence in front of every fourth picture's search and check and one behind (`frame_gen/work_timer.h`), and the work of two pictures still open counts as too long: that takes in the draws, which nothing times there.
- On Linux the end of each search is known. When more than a quarter of the motions came too late for their refresh for two seconds, the next smaller size is searched (`FrameGen::may_search_at`), and off comes only after the smallest. The other platforms go off.
- **Fractional V-Sync** holds each picture for its turn and keeps the loop meanwhile, so nothing could go into the refreshes between. While pictures are generated it stands aside (`FrameGen::takes_refreshes`): the stream's own go out at the next refresh, never later than it held them. It is back as soon as frame generation is off or rests.
- The screen has the refreshes and still none was generated for five seconds: said once, with the same words as for a screen without any (`FrameGen::watch_for_none`).
- Only when the screen has refreshes to fill (`worth_it`).

## The setting

**Frame generation on this device**, `frame_generation` / `list_frame_generation`, off by default, global, per PC and per game, and in the stream menu under **Picture**. The PC's own (Lossless Scaling) is **Frame generation on the PC** everywhere, so that the two cannot be confused. With both on the menu says that one is usually enough: the errors add up.

| Choice | Stored | `frame_gen::Method` |
| --- | --- | --- |
| Off | `off` | none: no `FrameGen` exists, and nothing of it runs |
| Automatic | `automatic` | The fastest right search, whichever it is; NVIDIA's and VideoToolbox's are not tried (`Method::tries`) |
| Nightjar's own | `own` | The shared shader |
| Graphics chip's own | `chip` | The chip's or driver's search, the fastest right one |

- **Graphics chip's own** is listed only where there may be one: Adreno on Android, NVIDIA's driver on Linux, any chip on Windows and Apple. A value that is stored stays listed.
- A chosen search that is wrong, missing or too slow gives way to the other kind, with a notice. Off only when neither fits. The two that are tried only for **Graphics chip's own** never stand in.
- The overlay and the stream menu name the search in use and its size. The overlay shows the shown rate beside the stream's, and never counts generated pictures as received ones.
- On the desktop another choice in the stream menu works at once (`frame_gen/setting.rs`): what ran is let go of and the searches are tried again. A stream that began without it may lack the renderer for it, and the menu offers to reconnect.
- On Android another way to find the motion works at once too. Off and back on take a new connection (`MediaCodecVulkanHelper.frameGenerationReconnects`), and the menu names the choices that do: the HDR format, the renderer in place of an upscaler, the spare swapchain images and the refresh rate vote are all picked for it at the start, and Off has to leave none of them behind.
- **Pacing.** It is not used with **Low latency** and **Ultra low latency** (`FrameGen::rest`): those show every picture at once and wait for no refresh. A stream with both says so once and names **Balanced**. The switch is offered in the setting and in the stream menu, as one action, and never made silently. With VRR in charge the pacing is not asked.

## Searches

| Search | Where | Notes |
| --- | --- | --- |
| Own shader | Vulkan, Direct3D 11, OpenGL ES 3.1, Metal | From coarse to fine, with the neighbours' and the last picture's vectors as candidates. One HLSL source, translated |
| `GL_QCOM_motion_estimation` | Adreno, Android | Luma in, RGBA16F vectors out, blocks of the driver's size |
| `ID3D12VideoMotionEstimator` | Windows | NV12 in, quarter pixels, block sizes and limits from `CheckFeatureSupport` |
| NVIDIA Optical Flow | Windows, Linux, from Turing | `VK_NV_optical_flow` on Vulkan, `nvofapi` for Direct3D 11. Checked against the headers and a fake driver, never run on such a card: tried only for **Graphics chip's own**, because a fault in the driver's library ends the whole app |
| `VTMotionEstimationSession` | macOS, iOS, iPadOS, tvOS 26 | Pixel buffers in and out. A vector for every 4 pixels, the middle one of each block: with one for every 16 it answers only in steps of 4 pixels. Each is found on 4 x 4 pixels alone, so thin lines and plain areas may stand still: tried only for **Graphics chip's own** |

Mesa's AMD and Intel drivers offer no optical flow, so they use the own shader.

## Tests

The same clips and scores as the prototype for the shared shaders (local only, the clips are not ours to publish), the test pictures for each search, and a device run for each platform: time to first picture, evenness of real pictures and input delay with it on and off. Any of them worse with it on is a fault.
