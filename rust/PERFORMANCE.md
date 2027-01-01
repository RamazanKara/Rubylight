# Rust performance evidence

[Documentation](../docs/README.md) · [Performance overview](../docs/performance.md) · [Features](../docs/features.md)

This is the dated measurement record. For a guided comparison, start with the [performance overview](../docs/performance.md). Each section below describes the source, version and fixture used at that time.

| Find a result | Recorded evidence |
| --- | --- |
| Text that flickers on a quiet PyroWave desktop: how often its picture size changed before and after, on the client's screen and in ten minutes of real use, and how long a change waits | [December 31, PyroWave text on a quiet desktop](#december-31-pyrowave-text-on-a-quiet-desktop) |
| Windows GPU encoding after a keyframe | [December 30, NVENC keyframes and overlap](#december-30-nvenc-keyframes-and-overlap) |
| Windows timers and claim CPU cost | [December 30, Windows frame claim timers](#december-30-windows-frame-claim-timers) |
| Host readback, native XInput, AMF H.264 header repair, packet recording and x264 wrapper | [December 29, host CPU work](#december-29-host-cpu-work) |
| Linux host | [December 24, UDP, audio and capture measurements](#december-24-linux-host-integration) |
| Nightjar PyroWave on Apple silicon | [December 16, contributor measurements on an M6 at 4K120](../client/docs/pyrowave-decode.md#apple-silicon-with-native-metal) · CPU, KosmicKrisp and native Metal across two client builds |
| Each game frame sent once, as it arrives: frames held back, lost and repeated in ten replayed 60 fps sessions and in twenty runs on the RX 7900 XT, beside a second animated window, with hitches, at exactly 60 and 120 fps, 8.0.1 against the change | [December 22, each game frame once, as it arrives](#december-22-each-game-frame-once-as-it-arrives) |
| AMF keyframe recovery while waiting for the next capture | [December 16, AMF output wakes](#december-16-amf-output-wakes) |
| Packet workers that wake after all chunks have been taken | [December 16, packet worker waits](#december-16-packet-worker-waits) |
| Enthusiast host performance (dual-mode IddCx 1.11 D3D12 copy-engine virtual display, AMD/D3D12 realtime priority retest, parallel AVX-512+GFNI/AVX2 FEC + `PacketSlab` GSO, PyroWave realtime Vulkan + adaptive depth, and NVENC SDK 13.0) | [December 8, enthusiast host performance](#december-8-enthusiast-host-performance-d3d12-copy-engine-vdd-amd-realtime-priority-parallel-transport-pyrowave-and-nvenc-sdk-130) |
| Automatic mouse mode's cursor state: the control thread's read of Windows' cursor and clip, and the encode loop before and after on an RTX 4070 | [December 2, automatic mouse mode's cursor state](#december-2-automatic-mouse-modes-cursor-state-control-thread-and-encode-loop) |
| HDR desktop streamed as SDR with BT.2446 Method B: GPU cost of the conversion with `hdr_sdr_tone_map` on and off, grey and saturated 4K, 1:1 and 1080p, 8 and 10-bit, compute and graphics paths, and the cheaper gamut step's error | [November 26, HDR desktop to SDR stream](#november-26-hdr-desktop-to-sdr-stream-bt2446-method-b-conversion-cost) |
| AMF output collected on a thread of its own, now the default: how often the blocking output query held a finished picture, the encode tail, end to end and CPU, AV1 and HEVC beside a 60 fps and an uncapped GPU load, 6.1.0's release package with the thread off and on | [November 20, AMF output on a thread of its own](#november-20-amf-output-on-a-thread-of-its-own-by-default) |
| The window in front counts as moving only after half a second: a strip behind a window repainting in bursts (the real one and a fixture), the October case of a 240 Hz window beside a VRR game, a hitching game beside it, and a window in front repainting for over half a second, 6.1.0's host against the fix | [November 20, the window in front counts as moving after half a second](#november-20-the-window-in-front-counts-as-moving-after-half-a-second) |
| A picture that is not the foreground window, behind a window that repaints: the 50 ms holds that failed the check's keyframe-request case on 6.1.0 and 6.0.1, in the host's claim trace, with the strip behind and in front, and in a Retroid run (the check's strip now runs in front; the host's rule is unchanged) | [November 20, a picture behind a window that repaints](#november-20-a-picture-behind-a-window-that-repaints-is-held-50-ms-at-a-time) |
| A game that sets its own display mode under the automatic frame cap (#133): frame intervals with a cap beside V-Sync at the display's rate, with V-Sync alone, at 1000 Hz with the cap and with an uncapped source; the display slowed mid-stream with RTSS as the cap, 6.0.0 against the cap that switches off; the default bitrate controller cutting on loss in a calm picture; congestion control cutting a light picture's bitrate on a clean link; why Adapt error correction is off by default | [November 19, a frame cap beside V-Sync at the display's own rate](#november-19-a-frame-cap-beside-v-sync-at-the-displays-own-rate-133-and-two-defaults) |
| HDR 4:2:0 chroma filtered in light instead of on PQ or HLG codes (#130, ClearType text tinted magenta): GPU cost of the host conversion at 1080p, 1440p and 4K, SDR and HDR, P010 and PyroWave, compute and graphics paths, release build (no change measured) | [November 18, HDR chroma filtered in light (#130), conversion cost](#november-18-hdr-chroma-filtered-in-light-130-conversion-cost) |
| AMF slice output taking its frame buffers from the frame pool instead of the heap: encode, encoded to first packet, send spread and page faults at 4K60 HEVC with 20 recovery keyframes (no change measured, kept as the smaller allocation) | [November 15, AMF slice output through the frame pool](#november-15-amf-slice-output-through-the-frame-pool) |
| Frame Warp: how much of a turn's input-to-picture gap it removes on a test game with known response, the learned gain and lag, lock time, a real game (Black Flag Resynced), GPU pass cost at 1080p to 4K, host processing on and off | [November 12, Frame Warp](#november-12-frame-warp) |
| Frame Warp's lens: what a turn leaves at the picture's centre, over the whole picture and at its edge at 70, 90 and 110 degrees against 4.0.0, the learned field of view and how soon it settles, Nightjar 5.0 with the new host, what the pitch roll leaves, the host's measurement cost | [November 12, Frame Warp lens](#november-12-frame-warp-lens) |
| Optimizations left after a full review: H.264 keyframe header scan, pooled rewrite buffers, a per-block send pool, FEC 16/8-byte tails (kernel restructure slower, dropped), a short first FEC block (no gain, dropped), Nightjar desktop drawing Windows planes straight to the back buffer and sampling Linux VA-API pictures in place, D3D11 bind on AMD (no gain), Linux V-Sync queueing (none), and what was dropped unbuilt | [November 11, what a full optimization review left](#november-11-what-a-full-optimization-review-left) |
| Sending a large frame block by block (`video_send_early_blocks`) on PyroWave, HEVC and AV1 at 1080p and 4K, AMF output prediction and output thread under GPU load (both kept off), fixed-rate pacing without a blocking output query, GFNI parity (`fec_gfni`) on the 8845HS against a no-GFNI control, and the whole build against 3.9.0 | [November 8, sending, FEC and AMF output after 3.9.0](#november-8-sending-fec-and-amf-output-after-390) |
| Rumble forwarding on ViGEm and VHF pads at 500 changes a second, idle and under HIGHEST CPU load, fast feedback poll (kept off), touch pinch frames per pass, keyboard and mouse behind a controller state, the new input fields of the stream timings line, the VHF feedback stall under load (also in the old build) | [November 8, gamepad feedback, touch and input under load](#november-8-gamepad-feedback-touch-and-input-under-load) |
| Fixed-rate pacing after review: frames noticed late, a stale phase, waits that bought nothing, frames just early of their phase; model against main and the final hardware A/B (other window, 1080p120, quiet desktop) | [November 1, fixed-rate pacing after review (final build)](#november-1-fixed-rate-pacing-after-review-final-build) |
| Fixed-rate claims held 1 to 3 ms after publish on main (12 to 16 % of frames, 60.1 claims a second): an early claim off a 120 Hz game's phase spending the credit later claims waited for, why rc.2 looked clean (machine load), model and A/B (fixed) | [November 1, fixed-rate claims that waited 1 to 3 ms after publish](#november-1-fixed-rate-claims-that-waited-1-to-3-ms-after-publish) |
| Another window's updates beside a 120 Hz game at 60 fps: claims in alternating 12.5 and 20.8 ms gaps, the phase of a source updating 2 to 4 times a period, replay of hardware captures, model and A/B on main (other window at 30 and 90 fps, CPU load, quiet desktop, VRR) (fixed) | [November 1, another window's updates beside a 120 Hz game at 60 fps](#november-1-another-windows-updates-beside-a-120-hz-game-at-60-fps) |
| AMF's AV1 screen-content tools (palette, integer motion vectors) and the high-motion quality boost on H.264, HEVC and AV1: driver defaults read back, quality, size and encode time on text and game content (none changed) | [November 1, AV1 screen-content tools and high-motion quality boost](#november-1-av1-screen-content-tools-and-high-motion-quality-boost-left-as-they-were) |
| Packed 4:4:4 against 4:2:0 on six text and UI scenes on the RX 7900 XT (quality at equal targets, bitrate for equal quality, encode time): should it be the Reference preset's default | [November 1, packed 4:4:4 as the Reference default, RX 7900 XT](#november-1-packed-444-as-the-reference-default-rx-7900-xt) |
| PyroWave's 9 ms send spread on loopback: the test client sends no link hint, so frames are paced at 1.25 times the wire budget; with a wired client's link hint (what Nightjar sends) send, host total and end to end at 20 and 400 Mbps | [November 1, PyroWave send spread with and without a link hint](#november-1-pyrowave-send-spread-with-and-without-a-link-hint) |
| Fixed-rate H.264 and HEVC frames held a frame period before the claim (3.0.0-rc.2): holding a frame for the fresher one across the host loop's wakes, late claims, host total and end to end on main (ABBA, VRR pair); other windows' compositions and claim cadence | [November 1, holding a frame for the fresher one across wakes (not kept)](#november-1-holding-a-frame-for-the-fresher-one-across-wakes-not-kept) |
| Slice delivery by picture size (`video_slice_delivery = auto`): 4K60, 1440p120 and 1080p60 on loopback and paced at twice the bitrate (the Wi-Fi pacing a `clientWireless` client gets), why the paced emulation and the phone gained little, the rule kept | [November 1, slice delivery by picture size](#november-1-slice-delivery-by-picture-size) |
| Retired compute queues and conservative GPU priority | [October 18, GPU validation](PERFORMANCE_WORK.md#october-18-retired-compute-queues-and-conservative-gpu-priority) |
| Real laptop client over Wi-Fi | [2.2.9 current receiver](PERFORMANCE_WORK.md#real-wi-fi-hardware-receiver-streams-october-12) · [Render to received, rc.24](PERFORMANCE_WORK.md#october-8-real-client-picture-age-over-wi-fi-rc24-laptop) |
| Other Sunshine hosts | [Vibepollo 2.0 baseline](performance/2026-10.md#against-vibepollo-20) · [rc.24 on the same GPU](PERFORMANCE_WORK.md#rc24-against-vibepollo-20-on-the-same-gpu) |
| Nightjar desktop at the display's own rate | [November 6, Nightjar desktop's rate](#november-6-nightjar-desktop-at-the-displays-own-rate) |
| Android video decryption with the phone's AES instructions | [November 6, Android video decryption](#november-6-android-video-decryption-with-the-phones-aes-instructions) |
| Nightjar desktop's video scheduling on Windows, not landed | [November 6, video scheduling](#november-6-nightjar-desktops-video-scheduling-on-windows-left-as-it-was) |
| Automatic pacing that stays under a rate that lost, not landed | [November 6, automatic pacing](#november-6-automatic-pacing-that-stays-under-a-rate-that-lost-left-as-it-was) |
| Reproduction and scope | [Probes](#reproduce-on-another-machine) · [Hardware covered](#hardware-covered) |
| PyroWave encode overlap, send buffer, Nightjar receive path | [November 10, PyroWave at 1.4 Gbps](#november-10-pyrowave-at-14-gbps-to-a-780m-laptop) |
| Temporal upscaler for Nightjar (SGSR 2 adaptation), not landed | [November 16, temporal upscaler](#november-16-a-temporal-upscaler-for-nightjar-measured-offline-not-landed) |
| A capped path and a busy PC | [November 17, a capped path holds its learned rate](#november-17-a-capped-path-holds-its-learned-rate-and-a-busy-pc-is-not-the-network) |

## December 31, PyroWave text on a quiet desktop

PyroWave codes every picture on its own, so the same text looks different at every
picture size, and `pyrowave::Interval` set that size from the time since the previous
picture. At 110 fps a new picture could use 16.7 ms of the bitrate, the repeats between
new pictures 9.1 ms, and a new picture right after another as little as 4 ms. On a
desktop where little moves, each small change therefore made all text on the screen
sharper or softer. Now every picture gets one period of the stream, 9.1 ms, while the
stream repeats pictures between the changes.

### On the client's screen

Host: 8.1.3 on Windows 11, RX 9070 XT, rebuilt from its tag with this change. Client:
Nightjar 8.3.0 on Windows 11, GTX 1070 Ti, 144 Hz. The stream was 1440p at 110 fps with
VRR, SDR 8-bit 4:4:4 PyroWave, set to 850 Mbps, between two sites.

A full-screen page of white text on blue scrolled for 3 s, stood still for 6 s and then
changed one 40×40 square in the rhythms below, the last one recorded on a real desktop.
In each part the client's screen was read back 100 times in 2 s, over 1280×960 pixels of
text without the square. A pixel counts as changed when a channel moved by more than 4
of 255 between two reads. The table counts the reads, of 99, in which more than 0.5 % of
the pixels had changed, and gives the largest share of the letters' pixels that changed
at once.

| The square changes | Before, two runs | After, one run |
| --- | ---: | ---: |
| Never | 0, 0 | 0 |
| Every 100 ms | 34, 18 (82 %) | 0 |
| 9 to 250 ms apart | 29, 33 (97 %) | 1 (27 %) |
| In pairs 9 ms apart | 35, 31 (79 %) | 1 (27 %) |
| 21 to 58 ms apart | 0, 0 | 0 |
| As on the real desktop, two parts | not run | 0, 1 (24 %) |

The three changes left come from the bitrate: each came within 50 ms of a new one the
client had asked for, as it does after losses. It asked for seven in this run, between
684 and 792 Mbps, and for none in the two runs before.

The build on the screen also let a running source put the link up to three periods
behind, which made uneven games wait in a model, so the change no longer does that. In
the model both give the page's pictures the same sizes in every part that was read back.

### In ten minutes of real use

The times at which the same desktop changed were recorded for ten minutes of ordinary
work with Desktop Duplication, without its pictures. After a model of the host's pacing,
18 new pictures a second were left. Fed through `StillRefresh` and `Interval`, this is
how often a minute the size changed by more than 3 % from one picture to the next:

| Stream | 60 fps | 90 fps | 110 fps | 120 fps | 144 fps | 240 fps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Before | 531 | 1239 | 1315 | 1272 | 1353 | 1372 |
| After | 2 | 0 | 0 | 0 | 0 | 0 |

At 110 fps the pictures took 46 % of the bitrate before and 36 % after.

### How long a change waits

`present_to_sent_ms` in the host's log, in the 5 s windows of ordinary use with 8 to 40
new pictures and at least 8 repeats a second, as the mean of the windows. The work was
not the same in both.

| | Windows | Mean | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| Before | 214 | 14.0 ms | 17.8 ms | 19.4 ms |
| After | 138 | 8.9 ms | 12.0 ms | 13.4 ms |

### What it costs, and what is left

- A new picture on a quiet desktop is smaller than before. Its text is as sharp as in
  the repeats, no longer sharper for a moment.
- After a repeat, the next 31 new pictures get one period each. In a model of a 60 fps
  game with a 70 ms hitch every 10 s, on a 110 fps stream, its pictures took 88 % of the
  bitrate instead of 90 %.
- Small changes beside a running video still change the picture size, because nothing is
  repeated there. In the model, typing beside a 30 fps video does so 841 times a minute,
  848 before.

A Linux host had the same fault before: 72 to 86 % of the letters' pixels changed at once
with the square every 100 ms, in four runs (8.1.5, KWin 6.8.4, HDR 10-bit). With the same
rule, in SDR 8-bit, 1 of 99 reads changed in one of its two runs and none in the other.
HDR has not been measured with it.

8.3.1 had a smaller rule: a new picture got no more than the repeats around it, but one
right after another still got only the time since, and four in a row without a repeat
counted as video. The same page on the same Windows PCs, one run: none changed with the
square every 21 to 58 ms, 16 of 99 reads every 100 ms (0.6 % of the letters' pixels at
once), 29 at 9 to 250 ms apart (79 %), 30 in pairs 9 ms apart (63 %), and 31 and 33 as on
the real desktop (80 and 97 %). On Linux (KWin, SDR 8-bit), also one run: none every
100 ms, 16 at 9 to 250 ms apart (45 %), 14 in pairs 9 ms apart (80 %), 2 at 21 to 58 ms
(88 %), and 6 and 9 as on the real desktop (87 and 97 %). Neither rule fully covers
changes just under the 60 ms after which a picture is repeated: one late picture can
still switch the quality once and back.

## December 30, NVENC keyframes and overlap

NVIDIA L4 (data center card), Windows Server 2022, driver 621.40. A hardware test
cycled four synthetic D3D12 textures through HEVC. A separate loopback UDP sender
paced 1280-byte chunks at 50 or 100 Mbps. Presentation times came from a simulated
latest-picture source. The test omitted physical capture, packet headers, FEC and
client display. The recovery, HDR, chroma, CUDA and fence checks passed.

The candidate admitted only one picture while NVENC held a requested keyframe,
unless the driver requested another input. Each arm ran twice in reverse order,
180 pictures per run. Every 14 pictures a keyframe request arrived 400 µs before
the next source tick, with an additional burst of consecutive requests. The age is
the median time from presentation to the first send of the following inter picture
(26 samples per arm, excluding startup). Rates include the bursts and exclude the
first 20 pictures of each run.

| Source | Mbps | Age, two slots → guard (ms) | Pictures/s, two slots → guard |
| --- | ---: | ---: | ---: |
| 1440p120 | 50 | 14.74 → 13.76 | 118.70 → 110.01 |
| 1440p120 | 100 | 15.72 → 13.76 | 117.83 → 109.74 |
| 4K60 | 50 | 26.85 → 21.06 | 59.94 → 55.29 |
| 4K60 | 100 | 29.15 → 21.98 | 60.02 → 55.16 |
| 4K120 | 50 | 15.94 → 12.20 | 118.95 → 110.57 |
| 4K120 | 100 | 16.06 → 13.68 | 119.07 → 109.56 |

Waiting through the keyframe often skipped a source picture. The default keeps two
slots. A second trial compared two slots, one slot and timed overlap on steady
120 and 240 Hz sources. At 1440p240, the two runs with two slots ranged from
187.88 to 239.99 pictures/s. That variation precludes a reliable timing rule.
Replaying the published December 2 median and p99 conversion and encode times
with a 2.25× pixel-count extrapolation to 4K also produced a counterexample.
At 240 Hz, timed overlap with a 500 µs margin fell from 187.0 to 186.2 pictures/s
even with a punctual timer. These extrapolated rates are model results.

## December 30, Windows frame claim timers

Only streams set to **Fixed grid** without VRR use the grid timer. **On arrival**
is the default, and VRR always uses it. Its wait changes when the next picture
is due while the encoder still has an output signal armed. Earlier output
polls and repeats stay on ordinary waits.

On a Windows laptop with a fixed 60 Hz panel, an optimized timing probe scheduled
240 claims per second. It used the real waitable timer on an input-priority thread.
Each arm ran twice for 1,440 deadlines in reverse order. The grid case always had
a fresh picture. The arrival case armed two signals, simulating pending capture
and encoder wakes without interrupting the wait.

| Wait | Mean overshoot, µs | p95 overshoot, µs | Thread CPU, % of one logical core |
| --- | ---: | ---: | ---: |
| Fixed grid, ordinary → precise | 532 → 260 | 1087 → 756 | 0.39 → 0.26 |
| Two signals, ordinary → precise | 632 → 237 | 1164 → 741 | 1.30 → 0.39 |

Each number averages the two legs. Windows charged thread CPU in increments of
about 0.26 percentage points per leg, too coarse to infer a saving. The 400 µs
tail could use at most 96 ms/s of additional spin time at 240 claims per second.
Late wakes, early signals and grid ticks without a new picture reduce that cost.
The panel did not present 240 pictures per second.

On a separate Windows PC, two 17-second AMF streams per build requested 120 fps
from a synthetic WGC window. Both builds delivered 4,043 frames. After discarding
two seconds per session, p95 time between claims moved from 8.924 to 8.858 ms
and p95 age at claim from 1.678 to 1.509 ms. The three 10-second 60 fps sessions
per build showed a wider p95 interval (17.206 → 17.407 ms). Both sets used
arrival pacing. The fixed-grid figures above are timer measurements only.

### Windows input during the streams

The client sent 1,000 mouse moves and 250 controller reports per second.
The median of the windows' receive-to-injection medians rose from 90 to 100 µs
with ordered desktop delivery. The median of their p99 values rose from 120 to
150 µs. The receive-to-injection clock includes the new handoff, the worker
wake and the driver call. The test did not time these steps individually.
The first 60 fps connection's peak control pass fell from 8.274 to
1.773 ms. The next two fell from 1.466 and 1.444 to 0.326 and 0.388 ms.

In separate 68-second laptop runs at full CPU load after second seven, the
median of the post-start control maxima fell from 1.740 to 0.336 ms. The largest
virtual mouse call in each run took 3.17 and 2.59 ms. The control maxima in
those windows were 3.331 and 0.281 ms. One window reached 6.1 ms when the load
started, with a 0.58 ms mouse maximum. The queue isolates desktop driver calls,
but a scheduler delay can still interrupt the control thread.

## December 29, host CPU work

Release microbenchmarks on Linux. Times are median thread CPU times
from nine warm runs during concurrent builds.
The XInput fixture counts writes to a stand-in device within one 250 ms
refresh interval. It excludes Windows driver time.

| Work | Before | After |
| --- | ---: | ---: |
| 100,000 identical native XInput reports | 100,000 writes | 1 write |
| H.264 recovery, 256 KiB keyframe | 70.5 µs | 12.8 µs |
| Same keyframe, SPS flag already set | 73.5 µs | 7.5 µs |
| 64 plain datagrams, all sent | 76.7 ns | 58.7 ns |
| 64 encrypted datagrams, all sent | 72.7 ns | 54.6 ns |
| x264 wrapper allocations and reallocations over 300 frames | 1,252 | 19 |

H.264 uses the first 64 bytes of the AMF LTR fixture padded with 0x55,
400 frames per run. The first case clears bit 6 of byte 10 before each run.
Each ledger run records 200,000 batches of 1,392-byte
datagrams. With every other packet sent, the plain and encrypted cases
went from 46.1 to 36.7 ns and 38.3 to 32.6 ns respectively.

The x264 result is the median of nine runs at 640×360, QP 18, four threads
and four slices, forcing a keyframe every 30 frames. Counts exclude
libx264 itself. The emitted bytes and piece lengths matched the previous
wrapper, including oversized slices and a 40-slice case.

## December 24, Linux host integration

Release builds on a Ryzen 7 H 255 with Radeon 780M, in private sessions on
loopback. These measurements cover development builds during integration.
They measure host work and receiver cadence. They exclude Wi-Fi and the
latency of a physical display.

[UDP transport](transport/src) on one pinned CPU, six interleaved runs per
build. Each case warmed up for 1,000 batches and measured 5,000 more.
The timer covers `Batch::send`. The receiver verified the length, order
and bytes of every datagram after each send. Mixed batches cycle through
1,200 to 1,204 bytes. Regular batches use 1,200. Figures are medians of
the six runs' 50th and 95th percentiles in microseconds.

| Batch | Earlier send path p50 / p95 | Native Linux p50 / p95 | System calls |
| --- | ---: | ---: | ---: |
| 8 mixed | 11.67 / 11.79 | 10.38 / 10.51 | 8 → 1 |
| 32 mixed | 46.32 / 47.37 | 40.00 / 41.39 | 32 → 1 |
| 8 regular | 3.58 / 3.61 | 3.55 / 3.58 | 1 → 1 |
| 32 regular | 8.77 / 8.86 | 8.73 / 8.81 | 1 → 1 |

Regular batches use UDP segmentation. The mixed path now uses
`sendmmsg` within one pacing interval and resumes at the first unsent
packet if the kernel accepts only a prefix. It adds no batching delay.

With a silent game and unrelated desktop sound, host CPU fell from 54.5%
to 46% of one core in eight alternating 8-second 720p60 software H.264
streams. The client received silence throughout. This comparison measures
moving process discovery and PipeWire activation off the packet sender.
Later tests with PC playback enabled and disabled verified that simultaneous
game streams mixed and another process's playback stayed out.

An independent check of the transport change alternated the two builds
over eight 720p60 software H.264 streams with an idle game. Both measured
43% of one core at the median. On the receiver the game remained silent
while the desktop played audio.

Optional static-area sharpening uses the same policy and feedback checks
as the Windows encoders. In 120-frame 640×480 software H.264 runs at 30 fps,
one textured half stayed still for 20 frames at a time and the other moved.
With 1.2, 2 and 4 Mbps targets, settled luma PSNR gained 1.01–1.35 dB on
the still half and lost 0.08–0.29 dB on the moving half. In a separate
180-frame 1080p60 run, conversion time rose from 0.39–0.40 to 0.59–0.61 ms.
These are synthetic scenes. The option is off by default.

In an isolated 720p30 H.264 Work session, 5 ms microphone calls could
repeatedly beat a pending picture to the coordinator. The sender now starts
the picture check early and gives it up to 0.25 ms to finish when a microphone
block is also ready. In four alternating release runs per build, each with a
two-second typing sequence before and after reconnect, Nightjar decoded
213 distinct pictures before the change and 477 after. The 95th percentile
interval between received pictures across those sequences fell from 395 to
46 ms. The median number of playback blocks received per sequence was 397
on the new build. All 112 keystrokes arrived each time. The member, video
feed and private worker main threads together used 12.8% of one core before
and 12.1% after at the median. This excludes the encoder threads, which
processed more pictures. These short runs include scheduler noise.

The shared controller worker now signals an empty input queue once on the
first arrival. In ten interleaved release runs per version with a simulated
stalled driver, median producer time per event dropped from 952 to 25 ns for
single reports and from 140 to 25 ns for batches of eight. Idle and one-at-a-time
delivery results were noisy. This measures queueing cost only.

The Linux software converter can draw a scaled cursor without copying the
entire desktop first. Across three alternating 27-frame samples, median
conversion to 720p fell from 2.86 to 2.01 ms for a 1080p desktop and from
10.23 to 6.37 ms for a 4K desktop. SDR output hashes matched. The optional
BT.2446 conversion took 2.94 ms on the 1080p desktop sample and 24.92 ms
on independently saturated BT.2020 noise, which exceeded a 60 Hz frame
period. These timings exclude encoding, and concurrent builds added variance.

The following VA-API runs used a Radeon 780M (VCN 4, Mesa 26.3.2) and
12-second Moonlight streams of a moving test picture, at 40 Mbps for 60 Hz
and 80 Mbps for 120 Hz. Headless Sway drew on the same GPU and shared its
buffers with the encoder. The receiver counted intervals over 1.5 frame
periods after a two-second warmup. Host CPU is a share of one core. Builds
ran on the same PC.

| Mode | Steady fps | Long intervals | CPU |
| --- | ---: | ---: | ---: |
| H.264 1080p60 | 59.70 | 2 | 10% |
| HEVC 1080p60 | 60.02 | 3 | 8% |
| AV1 1080p60 | 59.99 | 0 | 8% |
| HEVC 1080p120 | 119.98 | 0 | 14% |
| AV1 1080p120 | 120.00 | 0 | 12% |

With pictures copied through memory, as when a compositor shares no
buffers, the same 1080p60 streams took 20–22% of one core and had 2–3 long
intervals.

AMD encoders run at a variable rate whose peak is the stream's bitrate. At
a constant rate the encoder pads what a still picture does not need, and in
AV1 that padding hung and reset VCN 4. Twelve direct AV1 encodes without
padding, at 8 and 10 bits, 10–150 Mbps and 720p to 4K, and the streams
above ran without a kernel fault. A still 1080p60 desktop at 40 Mbps now takes 0.25 Mbps
in H.264 or HEVC instead of 40. Moving pictures kept their quality, at about
32.0 dB PSNR either way.

Since December 31, 2026, HEVC runs at a constant rate again and the host cuts
the padding off. At a variable rate the encoder does not keep to its buffer of
one picture: the first moving picture after a still scene took 12 times its
share (#511). H.264 and AV1 stay at a variable rate.

Measured by the reporter of #511 on an RX 9060 XT (VCN 5, Mesa 26.3.3), 1080p60
in 4:4:4 at 85 Mbps, ten times from still to moving: that picture shrank from
3.79 to 3.06 MB after a cut and from 2.25 to 1.66 MB in a pan, so it is smaller
but still far over its share. Encoding a moving picture takes 4.3 ms instead of
7.9, and a still screen stays at 1.6 Mbps.

The rest is the quantizer: a still picture gets a very fine one, and so does the
first moving picture after it. HEVC on AMD now has a lowest quantizer of 18, or
12 in HDR, for the whole stream, finer above about 1.3 bits a coded point, and
none above 3.6. In software encodes (x265 at a fixed quantizer), still text in
RGB against the source, and the first picture after a cut and in a pan:

| Stream | Without (10) | With (18, HDR 12) |
|---|---|---|
| 1080p60 4:4:4, 85 Mbps | 52.0 dB, 2.28 and 1.50 MB | 45.1 dB, 1.17 and 0.56 MB |
| 1080p60 4:2:0, 40 Mbps | 51.0 dB, 1.18 and 0.52 MB | 44.1 dB, 0.63 and 0.14 MB |
| 4K120 4:2:0, 150 Mbps | 51.7 dB, 4.74 and 2.07 MB | 45.0 dB, 2.52 and 0.54 MB |
| 1080p60 HDR, 40 Mbps | 43.8 dB, 0.63 and 0.15 MB | 41.9 dB, 0.51 and 0.10 MB |

Small text at these values looked like the source, also three times enlarged. At
18 in HDR (36.3 dB) it loses colour. 10 stands for no limit, as the reporter's
picture after a cut had that size.

On the reporter's RX 9060 XT (1080p60 4:4:4, 85 Mbps, ten cuts and ten pans, each
after ten still seconds), the first picture after a cut shrank from 3.06 to
0.86 MB and in a pan from 1.66 to 0.33 MB, and took 18 and 6 ms to send instead
of 64 and 35. All 20 were sent late before, and none with the limit. A still
screen stays at 1.6 Mbps, and its small text looked as sharp.

## December 22, each game frame once, as it arrives

Two things held back the frames of a game that runs at or below the
stream's rate. The host sent the last picture again whenever the game had
none ready for a slot, and such a repeat took the slot, the encoder and the
link of the frame that came right after it. And it paid for every picture
from a credit that refilled 1 % faster than the stream: a game that hitched
and caught up, or whose frames missed a refresh of a faster display now and
then, waited for credit with each frame, for seconds.

Now each new picture of such a source goes out as it arrives, at least 0.45
periods after the one before. Nothing is sent again until a picture is
60 ms late. A source counts as faster than the stream only if its last 16
pictures say so and either the pictures of the last second do too or it has
used up a reserve of eight frames. Then the newest picture goes out at even
slots, placed where the source's pictures are youngest; on a VRR display it is
the picture closest to each slot, as it arrives.

On Windows 11 26H2 a third cause showed up on the test PC. With a 60 fps
video in a second window, Windows Graphics Capture handed over every picture
with a new game frame twice, 60 % of the second ones with the same
timestamp. The host took an equal timestamp for a gap in the capture and
forgot the game's rhythm each time.

**Replays.** The capture sequences of ten user sessions at 60 fps (279,000
frames, 5 to 16 minutes each) and of runs on the test PCs, sent through the real pacing code of `98337b0964` and of this change. Late means
that a frame waited more than 3 ms after the host had it. The replay
reproduced four traced hardware runs almost frame by frame (12 of 12 late
frames, 414 against 407).

| Session | Late before | p95 wait before | Late after | p95 wait after | Lost before / after |
| --- | ---: | ---: | ---: | ---: | ---: |
| l731 | 3.2 % | 0.05 ms | 0 % | 0.05 ms | 1 / 0 |
| a76 | 4.0 % | 1.1 ms | 0 % | 0.05 ms | 3 / 0 |
| a797 | 4.3 % | 2.0 ms | 0 % | 0.05 ms | 2 / 0 |
| a76n | 6.0 % | 4.2 ms | 0.01 % | 0.05 ms | 1 / 0 |
| fg797 | 8.8 % | 6.3 ms | 0 % | 0.05 ms | 2 / 0 |
| a742 | 11.3 % | 7.3 ms | 0 % | 0.05 ms | 11 / 0 |
| smo75 | 14.9 % | 8.3 ms | 0.10 % | 0.05 ms | 44 / 0 |
| ll75 | 17.0 % | 8.7 ms | 0.01 % | 0.05 ms | 40 / 0 |
| stock797 | 26.5 % | 9.3 ms | 0 % | 0.05 ms | 11 / 0 |
| bal75 | 33.4 % | 11.1 ms | 0.18 % | 0.05 ms | 131 / 2 |

With a 1000 Hz pointer added to the first minute of `bal75`, captured with
Desktop Duplication from a 120 Hz display: 14.9 % late before, 0.3 % after;
from a 60 Hz display 76 % and 2.2 %.

**Hardware.** RX 7900 XT, Windows 11 26H2 (build 26300), a 5120x1440
display at 240 Hz, isolated release builds of `230e666265` (executable
SHA-256 AC72E4328E24) and of this change (408940E40C8A). Windows Graphics
Capture, HEVC 1920x1080 at 30 Mbps, a D3D11 receiver on the same PC. Five
cases of four 15 s runs in ABBA order, the first 3 s left out, means of the
two runs per build, about 720 pictures each (1,435 at 120 fps):

| Case | Late, before / after | p95 wait | Lost | Repeated | p95 age, drawn to decoded |
| --- | ---: | ---: | ---: | ---: | ---: |
| 59.9 fps, drifting across the refresh | 40 % / 0 % | 10.5 / 0.06 ms | 2 / 0 | 0 / 0 | 17.3 / 7.0 ms |
| the same beside a second window at 60 fps | 51 % / 0 % | 13.9 / 0.06 ms | 162 / 0 | 167 / 0 | 18.5 / 9.5 ms |
| the same with a 42 ms hitch every 0.8 s | 54 % / 0 % | 12.7 / 0.06 ms | 20 / 0 | 0 / 0 | 19.4 / 7.0 ms |
| exactly 60 fps | 0 % / 0 % | 0.06 / 0.06 ms | 0 / 0 | 0 / 0 | 6.9 / 7.0 ms |
| 120 fps on a 120 fps stream | 0 % / 0 % | 0.06 / 0.06 ms | 0 / 0 | 0 / 0 | 6.7 / 6.7 ms |

On a 60 Hz display that takes the newest picture at each refresh, the second
case repeats a picture 848 times a minute before and 49 times after.

```text
python rust/release/e2e.py --codec hevc --mode 1920x1080x60 --seconds 15 --skip-first 3 --bitrate 30000
  --motion-script jitter:16.69,16.69 --record --hw-decoder d3d11va --config minimum_fps_target=0
BUTTERPOLLO_E2E_RUST_LOG=info,pacing=trace, second window: BUTTERPOLLO_TEST_MOTION_REPAINTER=beside:60
```

About 90 made-up sequences look for the limits: hitches of 40 to 400 ms with
fast and slow catch-up, typing that turns into scrolling, menus at 144 and
300 fps before a game at 60, a video or a chat window beside the game,
pointers at 125 to 1000 Hz, 24 to 500 fps. The stream stays at its rate in
all of them. The reserve lets at most eight extra frames out after a pause,
where the client had none to show.

Known limits, as before this change or better:

- Before Windows 11 24H2 the capture does not say which window changed. A
  picture that Windows composes again without a new frame then looks like a
  new one (59.94 fps on a 120 Hz display with hitches: 25 % late, 46 %
  before).
- A pointer at 240 Hz or more that Windows Graphics Capture draws into the
  picture beside a 30 fps game still delays its frames.
- When a window in front of the game updates several times in a row, the
  game's frames wait up to 12 ms for a third of a second.

## December 16, AMF output wakes

AMF returns a large HEVC picture in slices. A keyframe is sent whole, so
the first slice can wake the video loop without giving it anything to send.
The loop treated that wake as spurious and stopped listening for output
until the next capture or the deadline. It now keeps the event in the wait
when AMF made progress, including when a scene cut was resubmitted as an
IDR. An empty queue still takes the existing sleep path. The Windows test
`admission_capture_wait_drains_joined_slices_without_another_capture` failed
before the change and passed after it.

RX 7900 XT, isolated Windows release builds from the same working tree
based on `8bcb36c5f6`, with the packet worker change below in both. The
host executable SHA-256 prefixes were `57bf090475c3ed64` before and
`8a44d09ff20d3fdc` after. The test receiver decoded on the same GPU over
loopback. Four 18 s runs in ABBA order with the following `e2e.py` options
and `BUTTERPOLLO_E2E_RUST_LOG=info,pacing=trace,idd_push=trace` all passed.

```text
--codec hevc --mode 3840x2160x120 --bitrate 100000 --seconds 18 --skip-first 3
--vrr --hw-decoder d3d11va --record --recovery 24 --config dd_hdr_option=auto
--config virtual_display_mode=per_client --config virtual_display_refresh=vrr --config capture=idd-push
```

| Measurement | Before | After |
| --- | ---: | ---: |
| Requested keyframes decoded | 48/48 | 48/48 |
| Mean claim to last packet for requested keyframes | 12.31 ms | 9.74 ms |
| Mean receiver request to arrival | 16.68 ms | 13.69 ms |
| Mean receiver request to decode completion | 21.48 ms | 18.33 ms |
| Steady arrival gaps over 12.5 ms, all frames | 46 | 11 |

Joined `frames.csv.idr.csv` to the host record by wire frame. The two
before runs had 23 long gaps each, the after runs 7 and 4. All four
delivered 120 distinct pictures/s to within 0.01 fps. The motion probe
lost focus during virtual display removal, over 1.8 s after the last
decode in every run. The harness now saves `motion-stream.log` after the
receiver exits, retaining the full `motion.log` through cleanup. A loss
during playback still fails the check.

With the changed build, a separate AV1 run using `--motion-script 120
--config minimum_fps_target=20` in place of `--recovery 24` passed at
120.005 distinct pictures/s with zero long gaps. Capture timestamp to
last packet was 5.45 ms median and 5.90 ms p99 after warmup. This run
showed no steady-state fresh-frame pacing or encoder/sender pressure
waits. AV1 uses whole frames. The HEVC result applies to keyframe
recovery and excludes client display time.

## December 16, packet worker waits

The packetizer used to wait for every worker it woke, even when the caller
had already processed all the chunks. It now closes the job to new claims
after taking the last available chunk and waits only for workers that took
a reference to the job. The same pool serves parity and packet encryption.

The video packet probe's `--slab` mode times the paced sender's contiguous
blocks, including borrowing and returning each buffer. The original mode
times individual packet vectors. Both check the first frame's wire bytes
against the other layout before timing.

```sh
python3 tools/dev.py cargo -- run --release --locked -p butterpollo-probes --bin butterpollo-video-packet-performance -- --slab
```

Linux, Ryzen 7 H 255, AVX-512 + GFNI, Rust 1.98.1, release profile. The
same probe ran against the worker pool at `611e7c3f69` and the change above.
Pinning the probe and its worker to one logical CPU with `taskset -c 0`
exercised delayed worker scheduling. Each number is the median of 14 round
averages per build in an ABBA run (seven 250 ms rounds per leg), in µs per
frame with 1392-byte packets, 20% FEC and AES-GCM.

| Data shards | Before | After |
| --- | ---: | ---: |
| 64 (serial) | 20.76 | 19.67 |
| 96 | 45.44 | 38.29 |
| 128 | 73.52 | 58.42 |
| 192 | 115.43 | 98.03 |
| 576 | 333.84 | 304.77 |

The serial case also varied with machine load. Multicore runs showed mixed
results, so the evidence supports avoiding a delayed wake only. First-frame
SHA-256 hashes matched across builds and layouts in all 14 slab cases.
The probe excludes capture, encoding and UDP transmission.

## December 8: enthusiast host performance (D3D12 copy-engine VDD, AMD realtime priority, parallel transport, PyroWave, and NVENC SDK 13.0)

Full-stack host optimizations landed in commits `c52d19d6e9` through `f83dcb3f42` (Waves 1–4) plus `rubylight-vdisplay` `7.7.0.8192`. Measured in shipping release builds (`[profile.release]`, thin LTO, 1 CGU) on two AMD systems:

- **Desktop (HOMEPC):** Ryzen 7 5800X3D, Radeon RX 7900 XT, Adrenalin `32.0.32029.2010`, Windows 11 25H2 (Build 26200).
- **Laptop:** Ryzen 7 8845HS (AVX-512 + GFNI), Radeon 780M iGPU, Windows 11.

### 1. Dual-mode IddCx 1.11 D3D12 copy-engine virtual display (`rubylight-vdisplay 7.7.0.8192`) + AMD `REALTIME` GPU priority

`rubylight-vdisplay` now links the IddCx 1.11 stub while keeping `IddMinimumVersionRequired = 10` and checking `IddCxIsVersionAvailable(1.11)` at runtime. On Windows 11 24H2+ it copies DWM surfaces into the shared frame ring on a dedicated D3D12 Copy Engine queue (`D3D12_COMMAND_LIST_TYPE_COPY`, requesting `GLOBAL_REALTIME` with `HIGH` fallback, zero barriers) instead of competing with games on the 3D graphics queue; on Windows 10 / 11 23H2 (or with `RLVD_FORCE_D3D11=1`) it automatically falls back to IddCx 1.10 D3D11. The driver also opts out of EcoQoS / timer coalescing, removes 500 ms periodic retained-frame copies, and elevates `rlvd-cursor`.

On the host, the October 18 RX 7900 XT `REALTIME` GPU priority hang was empirically re-tested on Adrenalin `32.0.32029.2010`: **0 hangs (`exit != 3`)** across 10+ loaded 99%-GPU runs, including two 60 s 10-bit FP16 HDR (`RgbaF16`) + HDR10+ soaks under `gpu_load.exe`. AMD now enables `REALTIME` GPU process priority (`priority=5`) and `D3D12_COMMAND_QUEUE_PRIORITY_GLOBAL_REALTIME` (`priority=10000`, fallback `HIGH` → `NORMAL`) for compute colour conversion, `idd-push` uses event-driven waits (`event_driven_wait_interval`), `capture_worker` runs on `Priority::input()`, and `Cursor` D3D11 SRVs are lazy so D3D12 compute does zero D3D11 cursor allocations. `HevcEnableVBAQ=1` measured 0.0 ms difference under 99% GPU load and stays enabled.

**Desktop ABBA (RX 7900 XT + 5800X3D, `tools/hw/catalog.yaml` `perf-*` cases, 20 s per leg, `gpu_load.exe` at 99% GPU load):**

Four legs compare `A0` (`7.6.0` host + `7.6.0.8185` D3D11 VDD), `A1` (`7.6.0` host + `7.7.0.8192` D3D12 Copy Engine VDD, isolating the driver change), and `B1`/`B2` (interleaved final full-LTO host `f83dcb3f42` + `7.7.0.8192` D3D12 VDD). Steady-window averages from `butterpollo.log`:

| Case | Arm | Host FPS | Capture mean/p95/p99 (ms) | Convert mean/p95/p99 (ms) | Encode mean/p99 (ms) | Present-to-send mean/p99 (ms) | Packetize / Send (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `perf-vdd-hevc-1440p120-load` (99% GPU, 150 Mbps) | `A0`: 7.6.0 + D3D11 VDD | 77.2 | 0.11 / 0.20 / 0.42 | 0.17 / 0.20 / 0.23 | 17.93 / 35.61 | 20.77 / 37.75 | 0.00 / 0.01 |
| | `A1`: 7.6.0 + D3D12 VDD | 117.6 | 0.07 / 0.15 / 0.40 | 0.17 / 0.20 / 0.22 | 7.34 / 13.50 | 8.51 / 17.79 | 0.00 / 0.11 |
| | `B1`/`B2`: Final + D3D12 VDD | **117.8–119.3** | **0.06–0.07 / 0.14 / 0.27–0.30** | 0.17 / 0.20–0.21 / 0.23–0.24 | **7.27–7.49 / 13.09–13.64** | **8.35–8.94 / 17.10–17.73** | 0.00 / 0.14–0.18 |
| `perf-vdd-hevc-4k120-load` (99% GPU, 200 Mbps) | `A0`: 7.6.0 + D3D11 VDD | 96.6 | 0.10 / 0.20 / 0.29 | 3.44 / 14.45 / 17.09 | 13.74 / 24.20 | 16.93 / 30.43 | 0.01 / 0.00 |
| | `A1`: 7.6.0 + D3D12 VDD | 103.6 | 0.07 / 0.14 / 0.26 | 1.87 / 5.03 / 6.19 | 11.25 / 16.85 | 13.21 / 18.60 | 0.01 / 0.18 |
| | `B1`/`B2`: Final + D3D12 VDD | **97.8–115.4** | **0.05–0.06 / 0.13–0.15 / 0.23–0.26** | **1.02–1.26 / 4.78–4.89 / 5.68–6.17** | **9.66–10.02 / 15.93–17.01** | **11.31–13.41 / 16.45–20.11** | 0.00–0.01 / 0.03–0.29 |
| `perf-vdd-av1-1440p240-load` (99% GPU, 200 Mbps) | `A0`: 7.6.0 + D3D11 VDD | 91.6 | 0.12 / 0.22 / 0.26 | 0.17 / 0.23 / 0.32 | 15.31 / 35.19 | 17.37 / 36.08 | 0.00 / 0.01 |
| | `A1`: 7.6.0 + D3D12 VDD | 143.8 | 0.08 / 0.14 / 0.16 | 0.16 / 0.20 / 0.21 | 6.14 / 13.13 | 6.73 / 13.48 | 0.00 / 0.01 |
| | `B1`/`B2`: Final + D3D12 VDD | **131.3–144.4** | **0.06–0.08 / 0.14–0.15 / 0.17–0.18** | 0.16–0.17 / 0.21 / 0.24 | **5.34–7.83 / 13.02–14.04** | **6.11–8.62 / 13.50–15.26** | 0.00 / 0.01 |
| `perf-vdd-hevc-1440p240-idle` (240 Hz, 250 Mbps + noise) | `A0`: 7.6.0 + D3D11 VDD | 239.8 | 0.07 / 0.09 / 0.12 | 0.21 / 0.72 / 0.82 | 3.19 / 3.75 | 3.98 / 5.74 | 0.03 / 0.26 |
| | `A1`: 7.6.0 + D3D12 VDD | 239.7 | 0.03 / 0.04 / 0.07 | 0.21 / 0.72 / 0.85 | 3.19 / 3.94 | 4.22 / 5.72 | 0.03 / 0.24 |
| | `B1`/`B2`: Final + D3D12 VDD | **239.9–240.0** | **0.03 / 0.04 / 0.06–0.07** | 0.21 / 0.72 / 0.83–0.84 | 3.24–3.27 / 4.01–4.06 | 4.26–4.37 / 5.77–6.12 | 0.03 / **0.20–0.25** |
| `perf-pyrowave-1440p120-2g` (WGC, 2 Gbps + noise) | `A0`/`A1`: 7.6.0 | 120.7–120.9 | 0.26 / 0.52–0.53 / 0.96–1.08 | 0.17 / 0.21–0.22 / 0.25–0.27 | 0.95–0.96 / 1.22–1.23 | 8.37–9.32 / 11.11–14.06 | 0.14 / 6.30–6.33 (e2e p99 20.75–21.38) |
| | `B1`/`B2`: Final | 120.7–120.8 | 0.27–0.31 / 0.58–0.59 / 1.20–1.30 | 0.17 / 0.22 / 0.27 | 0.97–1.00 / 1.26–1.30 | 9.40–9.76 / 13.34–14.00 | **0.11 / 6.22–6.27** (**e2e p99 19.78–20.52**) |

**60 s 10-bit FP16 HDR + HDR10+ soak under 99% GPU load (`perf-vdd-hdr-soak-load`, RX 7900 XT, `dd_hdr_option=auto`, `rubylight-vdisplay 7.7.0.8192` D3D12 Copy Engine, `priority=5`, compute `priority=10000`):** 0 hangs (`exit != 3`), `decode_failures = 0`, `format 10` (`RgbaF16`) copied on D3D12 Copy Engine in `0.04 / 0.05 / 0.07–0.14 ms` across 11 five-second steady windows (`100–112 fps` host output, `host_mean_ms = 0.019–0.023 ms`, `encode = 5.04–6.40 / 12.92–13.90 ms`, `present_to_send = 6.72–8.03 / 13.43–15.85 ms`, HDR10+ stats `submit = 16 µs`, `sample = 30 µs`, `splice = 0.79 µs`).

**PyroWave on RX 7900 XT:** `VK_QUEUE_GLOBAL_PRIORITY_REALTIME` (`1024`) is granted natively (`requested=1024 granted=1024`, 0 hangs), adaptive pipeline depth scales `1 → 2` at `>= 180 fps`, `>= 4K100`, or `>= 1.5 Gbps` (`slots=2` on `perf-pyrowave-1440p120-2g`, staying `1` in `lowest_latency`), single-pass sequence shifting avoids the second record walk in `RepeatCacheCore`, and `perf-pyrowave-1440p120-2g` packetization dropped `0.14/0.23/0.26 → 0.11/0.19–0.20/0.21–0.22 ms` (-21% mean) with end-to-end p99 down `20.75–21.38 → 19.78–20.52 ms`.

**Laptop ABBA (Ryzen 7 8845HS + Radeon 780M iGPU, 1080p120 HEVC 80 Mbps over 240 Hz VDD, 15 s per leg):**

| Scenario | Arm | Client FPS / int p99 (ms) | Picture age mean / p99 (ms) | Capture mean/p95/p99 (ms) | Packetize mean/p95/p99 (ms) | `gpu_load` game FPS (p95 ms) |
| --- | --- | --- | --- | --- | --- | --- |
| Idle 1080p120 | `7.6.0` + D3D11 VDD | 120.01 / 9.09 | 10.79 / 11.54 | 0.10 / 0.13 / 0.15 | 0.17 / 0.24 / 0.30 | — |
| | Final + D3D12 VDD | **120.00 / 9.09** | 11.00 / 11.96 | **0.06 / 0.10 / 0.12** (-40%) | **0.01 / 0.02 / 0.02** (-94%) | — |
| Loaded (`gpu_load 300:0:80`) | `7.6.0` + D3D11 VDD | 106.65 / 16.12 | 1366.8 / 2141.7 | 0.13 / 0.24 / 0.41 | 0.02 / 0.03 / 0.05 | 97.8 (9.997) |
| | Final + D3D12 VDD | **108.61 / 15.90** | **1079.1 / 1995.8** | **0.09 / 0.20 / 0.30** (-31%) | 0.02 / 0.03 / 0.05 | **99.2 (9.756)** |

On the same laptop (Wave 3B isolated driver A/B with identical host binary), switching `rubylight-vdisplay` from D3D11 to D3D12 Copy Engine cut idle capture `0.11/0.15/0.17 → 0.05/0.08/0.10 ms` (-55% mean), idle convert p95 `0.54 → 0.43 ms`, loaded `present_to_sent` p99 `25.97 → 20.97 ms` (-5.0 ms), and total CPU `11.9% → 10.2%`.

### 2. Transport, FEC, and encryption microbenchmarks (Wave 1 + Wave 2)

Replaced pure-Rust `chacha20poly1305` with `ring` (AVX2/AVX-512), added a persistent lazy packet worker pool (`parallel.rs`), contiguous `PacketSlab` / `SlabPool` for single-`WSABUF` UDP GSO (`slab.rs`, `batch.rs`), parallel AEAD sealing (`>= 96` packets), register-accumulated AVX-512+GFNI (4×64 B = 256 B tiles) and AVX2+GFNI (2×32 B = 64 B tiles) Cauchy parity kernels with balanced 4-row parallel stripes (`cauchy.rs`), GF(2^16) pipelined multi-block planning (`TARGET_BLOCK_DATA_SHARDS = 512`) with `early::send_gf16`, `SendBuffer::fit` on conventional video, `follow_client_link_default = true`, `SEND_BUFFER_CEILING = 32 MiB`, and `is_line_rate` hardware pacing bypass.

`packetize_bench` medians (`reusable = true`, seven 250 ms rounds, 20% FEC, SHA-256 wire-identical):

| CPU | Case | `7.6.0` median (µs) | Final median (µs) | Delta |
| --- | --- | --- | --- | --- |
| Ryzen 7 8845HS (AVX-512 + GFNI) | 192 shards plain | 154.08 | **131.52** | -14.6% |
| | 192 shards encrypted | 207.53 | **148.62** | **-28.4%** |
| | 576 shards plain | 473.20 | **399.28** | -15.6% |
| | 576 shards encrypted | 617.12 | **447.48** | **-27.5%** |
| Ryzen 7 5800X3D (AVX2) | 576 shards encrypted | — | — | **-51.4% (2.06×)** |

### 3. NVENC SDK 13.0 optimizations

All five Wave 4 NVENC changes were verified line-by-line against `rust/windows/abi/include/nvEncodeAPI.h` and `dynlink_cuda.h` plus fake-driver / fake-CUDA unit tests in `rust/windows/graphics/src/nvenc/tests/opt_tests.rs` and `cuda.rs`, and are recorded under **Behaviour taken from NVIDIA's headers** in [docs/nvenc.md](../docs/nvenc.md):

- Zero-SM-contention `lowest_latency` preset (`MULTI_PASS_DISABLED`, `enableAQ = 0`; `balanced`/`reference` keep quarter-res two-pass and spatial AQ).
- 3-engine Blackwell scaling (`2.45×` vs 2-engine `1.75×`) and `500 Mpix/s` pixel-rate auto-split threshold (`1440p144–360`, `4K120–240`).
- Hardware AV1 8→10-bit upconversion (`inputBitDepth = 8`, `outputBitDepth = 10` on NV12 for 10-bit SDR AV1 on API 12.2+, with P010 fallback on API < 12.2; HDR and HEVC keep 10-bit P010).
- Dedicated `nvenc-output` thread (`Priority::input()`) for D3D11 async sessions (`enableEncodeAsync == 1`), offloading `completionEvent` waits and write-combined bitstream copies off the video stream thread while keeping `nvEncUnmapInputResource`, DPB, scene-cut re-encode, and teardown on the session thread.
- CUDA primary context retention (`cuDevicePrimaryCtxRetain` / `cuDevicePrimaryCtxRelease_v2` with `cuCtxCreate_v2` fallback) to avoid context creation/teardown stalls across 10-bit 4:4:4 rebuilds.

## December 2: automatic mouse mode's cursor state, control thread and encode loop

What automatic mouse mode (#205) adds to the host. Release builds on an RTX 4070 (NVENC) under Windows 11, on a headless PC whose only display is Rubylight's virtual display (2560x1440, 288 Hz). Before is `origin/main` at `d0fe2c0668`, after is the change at `4f4832db14`. Both were built with `cargo build --release -p butterpollo --bin butterpollo`, with the same toolchain and target folder.

**Control thread.** While a client asks for cursor state, each control pass reads Windows' cursor and clip once (`GetCursorInfo`, `GetClipCursor`). `display_layout::os_cursor_cost`, 10,000 reads, three runs:

| Run | Average | Median | p99 | Max |
| --- | --- | --- | --- | --- |
| 1 | 0.79 µs | 0.80 µs | 0.80 µs | 8.2 µs |
| 2 | 0.79 µs | 0.80 µs | 0.80 µs | 24.7 µs |
| 3 | 0.82 µs | 0.80 µs | 1.50 µs | 19.3 µs |

The pass runs at most every 8 ms, so this is about 0.01 % of the control thread. The maximums are thread scheduling. A client that does not ask for state (stock Moonlight, older Nightjar) causes no reads.

**Encode loop.** The frame path's only change passes one existing bool (`separated`) to the cursor state each frame.

Method:
- `rust/release/e2e.py --record --skip-first 5`, HEVC 2560x1440 at 60 fps, NVENC, with the receiver decoding through D3D11VA.
- An isolated test host with its own config and ports. The installed host had no session.
- Six 45 s legs, interleaved before, after, after, before, before, after.

Medians from the joined timing record, ms, as the range over each arm's three legs:

| Stage | Before | After |
| --- | --- | --- |
| capture | 2.074–2.113 | 1.969–2.019 |
| convert | 0.189–0.192 | 0.188–0.190 |
| encode | 2.356–2.364 | 2.359–2.375 |
| host_total | 5.855–5.860 | 5.848–5.899 |
| end_to_end | 8.625–8.627 | 8.617–8.660 |

The p99 values match too:
- convert: 0.340–0.345 before, 0.340–0.346 after.
- encode: 2.516–2.527 before, 2.513–2.552 after.
- host_total: 21.35–21.49 before, 21.38–21.47 after.

The arms overlap in every stage, and the differences are within the spread between one arm's legs.

Capture was Windows Graphics Capture, not the Desktop Duplication the design names. On this headless PC, Desktop Duplication of the idle virtual display delivered no frame within 10 s, because the display driver takes no frames once its stream has ended. The PC has no physical monitor. The bool is passed the same way whatever the capture method.

The receiver does not ask for cursor state, so these legs measure the frame path without the control-thread reads above.

Every leg failed `e2e.py`'s gap check, with 32–46 intervals over about 25 ms per leg in both arms alike. With no stream driving it, Windows composes the virtual display at about 65 Hz.

Not measured: Desktop Duplication on a physical monitor, AMD AMF, and a whole stream with a client asking for cursor state (only the reads themselves were timed).

## November 26: HDR desktop to SDR stream (BT.2446 Method B), conversion cost

What `hdr_sdr_tone_map` adds to the colour conversion. `gpu_color::tests::sdr_tone_map_timing::gpu_sdr_tone_map_timing`,
release build, RX 7900 XT, driver 32.0.32029.2010, branch `feat/hdr-sdr-method-b`, its one commit on top of `5d1220a627`
with the gamut step below. A synthetic 3840x2160 FP16 source at an SDR white of 480 nits: three
grey bars (scRGB 0.5, 2.5, 6.0), or three saturated bars (pure sRGB red, green, blue at 6.0, where pixels take the
gamut step). 4:2:0 to SDR NV12 (8-bit) or P010 (10-bit), 1:1 and halved to 1080p. Each figure is the median of 128
GPU timestamp pairs, back to back after 32 warm-up conversions, averaged over two runs per arm in the order on, off,
off, on. Off is the setting off (divide by SDR white and clip), the default; on is the setting on.

The first build bisected the gamut intersection 12 times, as Foundation Sunshine does, and added 0.84 to 0.89 ms to
a saturated 4K frame on both compute paths. It now bisects 5 times and takes the cube's face on the chord between the
last colours inside and outside:

| Content | Output | Depth | Path | Off ms | On ms | Added ms | Added with 12 steps |
| --- | --- | --- | --- | --- | --- | --- | --- |
| grey | 3840x2160 | 8-bit | D3D12 compute | 0.201 | 0.254 | +0.053 | +0.051 |
| grey | 3840x2160 | 8-bit | D3D11 compute | 0.179 | 0.237 | +0.058 | +0.058 |
| grey | 3840x2160 | 8-bit | D3D11 pixel | 0.318 | 0.431 | +0.113 | +0.115 |
| grey | 3840x2160 | 10-bit | D3D12 compute | 0.205 | 0.252 | +0.047 | +0.050 |
| grey | 3840x2160 | 10-bit | D3D11 compute | 0.185 | 0.236 | +0.051 | +0.049 |
| grey | 3840x2160 | 10-bit | D3D11 pixel | 0.306 | 0.407 | +0.101 | +0.105 |
| grey | 1920x1080 | 8-bit | D3D12 compute | 0.187 | 0.199 | +0.012 | +0.015 |
| grey | 1920x1080 | 8-bit | D3D11 compute | 0.148 | 0.172 | +0.024 | +0.023 |
| grey | 1920x1080 | 8-bit | D3D11 pixel | 0.300 | 0.285 | -0.015 | -0.021 |
| grey | 1920x1080 | 10-bit | D3D12 compute | 0.197 | 0.200 | +0.003 | +0.013 |
| grey | 1920x1080 | 10-bit | D3D11 compute | 0.154 | 0.176 | +0.022 | +0.020 |
| grey | 1920x1080 | 10-bit | D3D11 pixel | 0.301 | 0.287 | -0.014 | -0.019 |
| saturated | 3840x2160 | 8-bit | D3D12 compute | 0.194 | 0.680 | +0.486 | +0.885 |
| saturated | 3840x2160 | 8-bit | D3D11 compute | 0.176 | 0.654 | +0.478 | +0.870 |
| saturated | 3840x2160 | 8-bit | D3D11 pixel | 0.310 | 1.206 | +0.896 | +1.648 |
| saturated | 3840x2160 | 10-bit | D3D12 compute | 0.206 | 0.659 | +0.453 | +0.843 |
| saturated | 3840x2160 | 10-bit | D3D11 compute | 0.185 | 0.653 | +0.468 | +0.860 |
| saturated | 3840x2160 | 10-bit | D3D11 pixel | 0.310 | 1.208 | +0.898 | +1.642 |
| saturated | 1920x1080 | 8-bit | D3D12 compute | 0.188 | 0.272 | +0.084 | +0.182 |
| saturated | 1920x1080 | 8-bit | D3D11 compute | 0.150 | 0.248 | +0.098 | +0.186 |
| saturated | 1920x1080 | 8-bit | D3D11 pixel | 0.298 | 0.454 | +0.156 | +0.348 |
| saturated | 1920x1080 | 10-bit | D3D12 compute | 0.192 | 0.279 | +0.087 | +0.177 |
| saturated | 1920x1080 | 10-bit | D3D11 compute | 0.155 | 0.253 | +0.098 | +0.185 |
| saturated | 1920x1080 | 10-bit | D3D11 pixel | 0.305 | 0.458 | +0.153 | +0.348 |

So the setting costs about 0.05 ms on a grey 4K frame and 0.45 to 0.49 ms on a fully saturated one on the compute
paths (about 0.9 ms on the D3D11 pixel passes), above the 0.1 ms aimed for: with each bisection step costing about
0.065 ms there, no root finder of this shape gets a saturated 4K frame under it. Real pictures lie between the two,
by their share of colours outside the stream's gamut. At 1080p output a saturated frame adds under 0.1 ms on compute.

Error of the gamut step, in 10-bit codes of the largest channel against a 40-step bisection (NumPy model, 70,000 to
141,000 out-of-gamut samples per set: SDR desktop colours to 480 nits, HDR to 1000 nits, and synthetic colours with
negative scRGB channels; BT.709 and SMPTE 170M targets), 99.9th percentile / maximum:

| Samples | 12 steps | 5 steps and chord |
| --- | --- | --- |
| SDR, 709 | 0.6 / 17 | 0.5 / 14 |
| SDR, 170M | 0.8 / 16 | 0.4 / 9 |
| HDR, 709 | 0.5 / 6 | 0.7 / 9 |
| HDR, 170M | 0.6 / 14 | 0.5 / 17 |
| Negative channels, 709 | 2.2 / 15 | 4.4 / 45 |
| Negative channels, 170M | 0.8 / 13 | 0.3 / 1 |

The GPU conversions stay within 1 (8-bit) and 4 (10-bit) codes of the CPU reference, and the reference within 1 code
of Foundation Sunshine's sixteen patches. Not measured: an NVIDIA or integrated GPU, PyroWave, 4:4:4, a real stream,
or capture of a real HDR desktop.

## November 20: AMF output on a thread of its own by default

Whether AMF's output query on the stream thread holds finished pictures, and what
`amd_output_thread` changes; it is now on by default. RX 7900 XT, the Rubylight 6.1.0
release package, isolated test host on loopback, the independent receiver with D3D11VA,
80 Mbps, `e2e.py --record --skip-first 5 --motion-at-rate` (claim trace on), 45 s per
run. O = the query on the stream thread (6.1.0's default, up to 1 ms per query), T =
`amd_output_thread`. Held = a fresh picture published while the stream thread was inside
a query, until the query returned and the stream thread took it (`QueryTrace`). Times in ms; end to end ends when the
receiver's decode ends. Host CPU is the test host's CPU time in % of one core, sampled
once a second (the idle installed host, which has the same name, included).

| Fixture | Arm | Runs | Held | Held p95 / max | In queries per frame | Encode p50 / p95 / p99 | End to end p50 / p95 / p99 | fps | Host CPU |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| AV1 1440p120, `gpu_load` at 60 fps | O | 3 | 0.7 % | 0.93 / 1.02 | 1.32 | 2.59 / 2.99 / 3.34 | 6.99 / 10.07 / 13.34 | 105, 114, 114 | |
| | T | 3 | 0.04 % | 0.00 / 0.01 | 0.02 | 2.54 / 2.79 / 2.93 | 6.53 / 12.43 / 15.69 | 111, 103, 104 | |
| AV1, the same with CPU sampled | O | 2 | 1.9 % | 0.95 / 1.05 | 1.26 | 2.56 / 3.01 / 3.28 | 6.78 / 12.21 / 14.90 | 103, 94 | 20, 22 |
| | T | 2 | 0.03 % | 0.01 / 0.01 | 0.02 | 2.54 / 2.79 / 2.89 | 6.22 / 11.16 / 15.35 | 97, 96 | 24, 23 |
| HEVC 1440p120, `gpu_load` at 60 fps | O | 3 | 2.0 % | 0.92 / 1.05 | 1.43 | 2.79 / 3.15 / 3.42 | 7.31 / 11.45 / 14.02 | 100, 104, 115 | 24, 22, 20 |
| | T | 3 | 0.06 % | 0.03 / 0.03 | 0.02 | 2.77 / 2.91 / 3.00 | 7.46 / 11.70 / 15.06 | 111, 101, 116 | 26, 25, 24 |
| AV1 1440p120, `gpu_load` uncapped | O | 2 | 3.9 % | 1.37 / 1.80 | 1.44 | 2.57 / 3.47 / 5.42 | not comparable | 32 to 56 | |
| | T | 2 | 0.0 % | | 0.02 | 2.45 / 3.32 / 3.65 | | | |
| AV1 4K120, `gpu_load` uncapped | O | 2 | 7.1 % | 1.39 / 2.18 | 3.51 | 5.26 / 7.25 / 8.27 | | | |
| | T | 2 | 0.3 % | 0.06 max | 0.03 | 5.21 / 7.03 / 7.46 | | | |

Runs alternated OTTOOT (OTTO for the pairs). The time in queries is mostly the encode
itself: encode is stamped when the stream thread collects, and its medians agree within
0.05 ms beside the 60 fps load (0.12 ms uncapped). What the query on the stream thread costs is the held pictures and the encode
tail, p99 0.4 ms later beside the 60 fps load and up to 1.8 ms later beside the uncapped
one. The largest sums in one claim under the uncapped load (157 and 208 ms) were 144 and
190 one-millisecond queries in a row while the saturated GPU's output was late, not a
driver stall; no query took 50 ms in either arm.

End to end did not improve. Its p99 was later with T in all three sets (AV1 2.4 and 0.5 ms,
HEVC 1.0 ms); AV1's median was 0.5 ms earlier, its p95 later in the first set and earlier in
the second. The first set's lower T frame rates
came from elsewhere on the PC: the test app itself lost frames in the first 20 s of all
three T runs, at 73 to 79 % machine CPU against 43 to 59 %; in the sampled pair it
rendered 120 fps throughout in every run, the extra load was Defender, Orca and system
services, and the host differed by 2 to 3 % of a core. HEVC: the median 0.15 ms and p99
1 ms later, inside run-to-run spreads of 1.9 and 3 ms; November 8's later median (0.8 to
1.7 ms) did not recur on the current code. The thread costs 2 to 4 % of a core, as on
November 8. The receiver's host processing figure reads 0.0 ms with the thread against
0.21 to 0.37 ms mean without: it starts before the output query, so it held that query's
wait. Not measured: H.264, PyroWave (no AMF), other AMD GPUs, a real network.

The thread first kept querying between frames, about 1,000 times a second; 5a299f9f1 parks it
once the last frame is taken. Same-code pair, e31858152 (B) against 5a299f9f1 (F), AV1
2560x1440 at 120 fps, 80 Mbps, beside a 60 fps GPU load on the RX 7900 XT, order BFFBFBBF
(`D:\CodexArtifacts\amf-poll-check\runs-thread2`): the output thread used 2.65, 2.38, 2.36
and 2.24 % of a core with B against 1.50, 1.06, 1.39 and 1.08 % with F; encode p50 was
2.51 ms in both, and pictures published during a poll stayed at 0.1 %. The paced-claim share
(B 26 to 75 %, F 35 to 67 %) and the long intervals (B 23 to 149, F 58 to 160) spread as
widely within each arm as between them, so the later p95 an earlier pair against 6.1.0 showed
came from the pacing commits 6.1.0 lacks, not from parking. The first four runs had a build
beside them (41 to 66 % machine CPU against 17 to 24 %); the thread's figures were the same
in the quiet four.

## November 20: the window in front counts as moving after half a second

The fix for the holds recorded in the next section. `Freshness::observe_focus`
now counts the foreground window as animating only once its pictures have come
at most 50 ms apart for 500 ms (`FOCUS_SUSTAINED`); before, its second picture
within 50 ms was enough. And the source phase no longer learns from captures
that only extend the focus picture.

**How the real window repaints.** The publish lines of the pacing trace now
carry the focus label. The window in front in the failed check (a terminal app
with agents printing) repainted 176 times in 12 s: mostly every 83 ms, with
short bursts between (4 to 21 ms apart). Its longest run of pictures at most
50 ms apart lasted 167 ms, and no run reached 500 ms.

**Hardware A/B** (RX 7900 XT, desktop 5120x1440 at 240 Hz, HEVC 2560x720 at
60 fps, 12 s streams with the strip at the stream rate, `minimum_fps_target=20`,
nobody at the PC). A is the published 6.1.0 package, B the same package with
the fix's host (release build, 2026-11-20, before the source phase read each
capture's own label; the final build's runs follow the table). All four rows
ran within 6 minutes.

| Case | A: steady fps, intervals over 1.5 periods, max | B |
| --- | --- | --- |
| strip behind the real window in front (the original failure) | 56.05, 21, 50.4 ms | 60.00, 0, 18.5 ms |
| strip behind a window repainting 3 times 16 ms apart every 0.52 s (`hevc-behind`) | 56.11, 17, 51.1 ms | 60.00, 0, 21.9 ms |
| strip in front under VRR, a window beside it repainted at 240 Hz (the October case) | 60.07, 0, 21.6 ms | 60.00, 0, 19.9 ms |
| as above, the strip hitching 80 ms every 90 frames | 59.34, 6, 50.4 ms | 59.43, 6, 46.3 ms |

In the October case B's trace has 2,846 captures of the window beside the strip
in 12 s, 2,495 of them extending the strip's picture: the protection works
there. The receiver's picture age improved with B (p95 19.6 against 15.8 ms,
max 22.6 against 16.6 ms). With the hitching strip the run of focus pictures
starts over at each hitch, so 2 of 3 seconds are protected; the stream came out
the same on A and B (57.3 and 57.4 unique fps, picture age p99 75 and 72 ms).

**The final build** (the landed code, release build 2026-11-20, the same
package and settings, 2 minutes apart): behind the real window in front A gave
55.42 fps with 26 intervals over 1.5 periods (max 51.1 ms) and B 60.00 fps with
none (max 21.6 ms, 59.66 unique fps, picture age p95 12.0 ms); `hevc-behind`
60.01 fps, none, max 19.1 ms; the October case 60.03 fps, none, max 18.0 ms,
picture age p95 15.3 ms; the hitching strip 59.35 fps with its 6 hitches, 57.3
unique fps.

**What is left.** A window in front that repaints without a pause for longer
than half a second still counts as moving, and the picture behind it then waits
for its next repaint, or up to the minimum frame rate's period when it stops: a
window repainting at 60 Hz for 0.6 s of every second gave 9 intervals over
1.5 periods on both A and B, with 53.8 unique fps on A against 58.4 on B and a
picture age p95 of 28.3 against 16.4 ms. A game that hitches longer than 50 ms
goes without the protection for half a second afterwards.

**In the simulation** (`stream_policy` tests): bursts of 2 to 12 repaints 12 to
30 ms apart every half second leave a 60 Hz strip behind them as paced without
focus labels, on a fixed-rate and a VRR desktop, against strip frames up to
66 ms apart before. In 16 seeds of the October scenario, the phase learner fed
with every capture failed one seed with main's rule (game frames about 3 ms old
at p95) and another with the new rule; fed only pictures, none of 96 cases
fails. Bounding the wait by the window's own next picture helped continuous
repaints but made a game hitching every second worse (picture age p95 16.6
against 24.6 ms), so it was left out.

Results: `D:/CodexArtifacts/fix-found/host/run` (`e2e-orca-*`, `e2e-behind-*`,
`e2e-vrr-beside-*`, `e2e-hitch-beside-*`, `e2e-sustained-*`; the final build's
runs end in `2`).

## November 20: a picture behind a window that repaints is held 50 ms at a time

**What failed.** The check of the published 6.1.0 package (`check.ps1`, RX 7900
XT, desktop 5120x1440 at 240 Hz, HEVC 2560x720 at 60 fps) failed its
keyframe-request case (`e2e.py --recovery 16`, strip at the stream rate,
`minimum_fps_target=20` as an unconfigured host has) twice in a row: 55.9 and
56.4 fps in the steady window, 24 and 26 frame intervals of about 50 ms, 43 and
37 strip frames skipped, all 16 requested keyframes delivered, 9 ms after the
request on average. Nobody had touched the PC for four hours. The check of
6.0.1 failed the same way once on November 19 (56.3 fps, 21 intervals of 50 ms,
36 skipped) and passed 90 minutes later. Between the two releases
`stream_policy.rs` changed only in the bitrate budget, and `capture_policy.rs`
and `capture/focus.rs` not at all.

**Cause.** The host's claim trace of the second failed run has 24 waits of 43
to 51 ms between claims in 12 s, about one every 0.52 s: eight before the first
requested keyframe and four after the last, so they do not follow the requests.
The strip's compositions kept being published during a wait. The foreground
window was a terminal application with text being written, which did not reach
the strip (128 rows at the bottom of the display). `Freshness::observe_focus`
counts the foreground window as animating once two of its pictures are at most
50 ms apart (`FOCUS_ANIMATING`); another window's update then extends the focus
window's picture, and `Pacer::decide` waits `static_period` for it, which is
the minimum frame rate's period: 50 ms at the default of 20, one frame in the
check's other cases, which set the minimum to the stream rate. By the code a
strip update inside the bounds of the window in front counts as that window's
own, so where the window lay decided whether a run passed; no run checked that.

**Same package, 22 s apart, nobody at the PC** (12 s streams, steady window):

| Strip | Steady fps | Intervals over 1.5 periods | Interval p99 / max | Strip frames skipped / sent again | Case |
| --- | ---: | ---: | ---: | ---: | --- |
| behind the window in front, as in the failed check | 56.46 | 19 | 50.5 / 51.3 ms | 33 / 2 | fails |
| as the foreground window | 60.00 | 0 | 18.2 / 23.6 ms | 0 / 0 | passes |

**On a device.** The Nightjar release check's Retroid Pocket 6 run (debug build
of the 6.1.0 tag, 60 s, the strip at 60 Hz on the same desktop) behind the same
window: 3,022 and 3,017 frames in 53.4 and 53.9 s (56.6 and 56.0 fps), 160 and
132 gaps over 25 ms, none over 100 ms; the host's own log reads 53.6 to 57.5 fps
in its eleven windows of each run, beside 64 to 71 source pictures and 73 to 82
captures a second. With the strip as the foreground window: 3,232 frames in
53.8 s (60.1 fps), one gap over 25 ms, host log 59.5 to 59.6 fps beside 60 to
62 source pictures a second. Two earlier rows of that rig show the same pattern
(145 and 90 gaps over 25 ms); what was in front of the strip then was not
recorded.

**Changed.** In the keyframe-request case and its control the check's strip now
runs as the foreground window, as a game does
(`BUTTERPOLLO_TEST_MOTION_FOREGROUND`, set by `e2e.py`), and the case fails
with that reason when the strip was seen behind another window.

**Not changed then.** The host's rule, which the next record (above) changed
the same day, with a check case for it (`hevc-behind`).

## November 19: a frame cap beside V-Sync at the display's own rate (#133), and two defaults

**The report.** Rubylight 6.0.0, RTX 5070 Ti, 4K60 HDR HEVC to a Shield TV over
Wi-Fi: "frame drops into the 30s" where other hosts held 60. The host log
shows a healthy pipeline (encode 3 to 4 ms, the link at its full 63 Mbps, no
bitrate change) and a source that falls to half its rate for about 2 s about
every 20 s: per 5 s window the game delivered 60, 60, 47, 55, 60, 60, 45, 57,
57, 60, 48 new pictures a second, and the send intervals of the low windows
have p95, p99 and maximum at 33.4 to 34.7 ms, every other frame shown twice.
Nine seconds after the game started the stream's virtual display went from the
1000 Hz the host had set to 60 Hz (the driver's `commit_modes2` line, and
`display_fps=60.0` in every warning after it): the game ran in exclusive
fullscreen and set its own mode. The automatic frame cap stayed at 60.000 fps
(RTSS, NVIDIA Reflex mode), so the cap and the display's refresh ran at almost
the same rate and drifted across each other. The console said nine times that
the game was rendering below the stream's rate.

**Setup of our run.** Host: the Rubylight 6.0.0 release package, an isolated
host run as SYSTEM (own profile and port, `virtual_display_layout = extended`,
physical displays untouched), RX 7900 XT, AMF HEVC 1080p60, direct driver push
capture. Client: the repository's `moonlight-client.exe` on the same PC over
loopback (the laptop was not reachable), so its decode shared the GPU and
nothing here is an end-to-end number. Picture: `motion_probe` on the virtual
display. One 240 s leg per arm in the order A to E, the first 30 s left out;
intervals are differences of the frames' `presentation_us` (the RTP stamp,
11 us steps).

| Arm | Display | Frame pacing | Intervals more than 4 ms off 16.67 ms | Over 25 ms | Source fps per 5 s window, min / median |
|---|---|---|---:|---:|---|
| A | 1000 Hz | automatic RTSS cap at 60, probe timer at 60, `Present(1)` | 2.56 % | 50 | 59.8 / 60.0 |
| B | 60 Hz | probe timer at 59.95 fps, `Present(1)` (a cap beside V-Sync, 0.05 Hz apart) | 4.93 % | 2 | 31.4 / 59.8 |
| C | 60 Hz | probe timer at 60.000 fps, `Present(1)` (a cap beside V-Sync at the same rate) | 17.34 % | 54 | 33.6 / 54.6 |
| D | 60 Hz | `Present(1)` alone: the display's refresh paces the probe | 0.06 % | 0 | 59.8 / 60.0 |
| E | 1000 Hz | no cap (`frame_limiter_provider = none`), `Present(1)` alone: about 120 fps | 0.31 % | 7 | 119.6 / 120.0 |

Off-cadence intervals per 10 s bucket:

- B: 106, 96, 30, 238, 56, 7, 10, 0, 10, 0, 12, 0, 14, 0, 10, 0, 10, 0, 14, 0, 8.
  After the first minute a group of 10 to 14 comes every 20 s, the period two
  rates 0.05 Hz apart cross at, and the report's.
- C: 0, 0, 0, 67, 198, 258, 234, 181, 123, 114, 109, 126, 104, 86, 123, 66, 52,
  13, 98, 8, 211. Two rates this close cross slowly, so the frames sat at the
  refresh edge for most of the run (mostly 27 ms intervals; windows with 34
  new pictures a second).
- D: 8 intervals in the whole run.
- A: 0, 0, 0, 37, 275, 6, 5 and then none: one burst in the second minute.
  Builds ran on this PC during the batch, so a single burst may not be the
  stream's; the November 16 run of this arm to the laptop had 0.04 %.
- E: the host kept 60 submitted and 60 sent frames a second in every window
  while it captured 120.

A cap that runs beside V-Sync at the display's own rate disturbs the frames at
the rate the two drift apart, and the display's refresh alone (D) paces them
evenly. The automatic cap of a virtual display now switches off while the
display refreshes at less than one and a half times the cap, which is arm D,
and comes back when the display is fast again (`cap_suits_display` in
`rust/core/src/framegen.rs`, `follow_display` in `rust/windows/src/limiter.rs`).
Off is RTSS with no limit in place of the cap, RTSS left running; the user's
own RTSS values return when the stream ends, as they always did. A cap the
user asked for (`frame_limiter_enable`) stays.

**The display slowed mid-stream, RTSS as the cap.** Same isolated host setup,
client and probe; the probe ran `Present(1)` alone, so RTSS's limit (60 fps,
`SyncLimiter` 1 as the user's profile had it) was the only cap. A helper set
the virtual display to 60 Hz about 60 s into the stream and back to 1000 Hz at
150 s, as a game does on entering and leaving exclusive fullscreen; 240 s a
leg, the 10 s after each change left out. One leg on the 6.0.0 package's
executable, two on builds of this change (`fixture` profile; the second after
the journal was made to drop the host's claim on the zero once the cap is
back). One later edit ran in no leg: what the host records when RTSS does not
confirm a change, which the build and the unit tests cover.

| Host | Phase | RTSS limit | Source fps per 5 s window, min / median | Intervals more than 4 ms off 16.67 ms | Over 25 ms |
|---|---|---|---|---:|---:|
| 6.0.0 | 1000 Hz | 60 | 59.5 / 60.0 | 0.94 % | 27 |
| 6.0.0 | 60 Hz | 60 | 30.9 / 54.7 | 14.82 % | 605 |
| 6.0.0 | 1000 Hz again | 60 | 59.8 / 60.0 | 0 % | 0 |
| this change, leg 1 | 1000 Hz | 60 | 59.8 / 60.0 | 0.12 % | 1 |
| this change, leg 1 | 60 Hz | none | 58.7 / 60.0 | 0.29 % | 7 |
| this change, leg 1 | 1000 Hz again | 60 | 59.6 / 60.0 | 0.83 % | 9 |
| this change, leg 2 | 1000 Hz | 60 | 59.5 / 60.0 | 0.29 % | 2 |
| this change, leg 2 | 60 Hz | none | 57.5 / 60.0 | 0.32 % | 8 |
| this change, leg 2 | 1000 Hz again | 60 | 59.8 / 60.0 | 0 % | 0 |

Off-cadence intervals per 10 s bucket of the 60 Hz phase: 6.0.0 27, 32, 66,
267, 169, 51, 2, 8; this change 3, 0, 0, 0, 0, 0, 1 and 2, 0, 0, 0, 0, 0, 0, 4.
The 1000 Hz phases differ between legs as much as between hosts (0 to
0.94 %), so only the 60 Hz phase tells the two apart.

What the host did in both legs: it saw the 60 Hz mode with its next 5 s
timing window and took the limit off 0.4 s later, saw 1000 Hz again the same
way and had the limit back 0.4 s after that. RTSS's `Limit` /
`LimitDenominator` / `SyncLimiter` read 120 / 1 / 1 before the stream (the
user's own profile), 0 / 1 / 1 at 100 s with the zero named in the recovery
journal as the host's, 60 / 1 / 1 at 200 s and 120 / 1 / 1 after the stream,
the journal settled and the RTSS the host had started gone. Until the next
timing window the old state runs on, so the cap stays beside V-Sync for up to
5 s after the display slows. After the limit came back the probe still ran
above it for a while: 61.8, 66.5 and 59.6 new pictures a second in the next
three windows of leg 1 (up to 159 captured), 62.7 in one window of leg 2,
while the stream kept sending 60.

Not measured: NVIDIA and RTSS's Reflex mode as the cap, a real game setting
the mode itself, 4K or HDR, a game without V-Sync (which runs uncapped while
its display is slow, as on a host without a limiter), a client on another
machine. Arm E ran in the extended layout, where the probe reached only
120 fps; an uncapped game on a host without RTSS, alone on a 1000 Hz display
and under GPU load, is not measured. An earlier build gave RTSS the user's
own profile back while the display was slow (their 120 fps limit, RTSS still
running): 3.32 % of the 60 Hz intervals were off, which is why off means no
limit. Artifacts: `D:\CodexArtifacts\smooth-defaults-results\`, `beat\` for
the five arms and `standdown\` for the legs with the display slowed.

**Congestion control on a light picture.** A Retroid session on the installed
host with `congestion_control = true` (off by default): 37 overuse cuts in
about 20 minutes with 24 of 1,019,576 packets lost and a queueing delay p95 of
2.63 ms. The cuts came while the picture needed far less than the 33 Mbps the
stream may send: the client received 1.4 Mbps, the controller cut to 0.85 of
that, half the rate per report, and the encoder ended at 2.6 Mbps; the rate
came back in 8.2 s at the median and 30 s (the cap of that measure) at worst,
because it cannot grow while little is sent. A stream that sends less than two
thirds of its rate is now cut only when a queue of 10 ms or more stood through
the whole 500 ms window (since December 22 `Congestion::queue_stands`). In the
controller's link model, 21 s of a 33 Mbps stream whose picture needs 1.4 Mbps
over a link that slows for 120 ms every 3 s: 30 cuts before, none after, and a
stream sending 25 of 50 Mbps into a 20 Mbps link still comes down below the
link (`rust/core/src/congestion/tests.rs`). The device runs are below.

**Delay-based bitrate control over real Wi-Fi (December 22).** The A/B that
decides whether `bitrate_adaptation = delay` becomes the default: a Retroid
Pocket 6 on 5 GHz Wi-Fi (-42 dBm), the RX 7900 XT host on wired Ethernet,
1080p60 HEVC, `motion_probe` noise at 60 fps so the encoder fills its bitrate,
40 s legs in mirrored order, the first 6 s left out. Latency is capture to the
planned display time (this decoder reports no measured one). "Default" is the
default controller with `BUTTERPOLLO_CONGESTION_SHADOW=1`. The download is four
TCP flows to the Retroid itself. Each cell lists the legs.

| Case | Controller | Cuts | Encoder, Mbps | Latency p50, ms | p95, ms | Frames lost |
|---|---|---|---|---|---|---|
| 40 Mbps, clean | default | 0, 0 | 31.0, 31.0 | 27.2, 27.0 | 39.0, 39.4 | 0, 0 |
| | `delay`, 8.0.1 | 3, 10 | 28.6, 19.2 | 28.4, 28.7 | 37.7, 36.7 | 0, 0 |
| | `delay`, fixed | 0, 0 | 31.0, 31.0 | 27.7, 30.0 | 32.9, 40.6 | 0, 0 |
| 40 Mbps, download | `delay`, 8.0.1 | 15, 18 | 12.9, 8.9 | 36.0, 34.8 | 44.9, 42.5 | 0, 0 |
| | `delay`, fixed | 0, 0 | 31.0, 31.0 | 30.7, 30.9 | 40.2, 38.2 | 0, 0 |
| 150 Mbps, download | default | (shadow) | 119, 113, 119 | 35.7, 37.9, 35.0 | 50.4, 51.5, 47.3 | 7, 10, 0 |
| | `delay`, 8.0.1 | 18, 19 | 58.9, 53.4 | 33.4, 32.9 | 42.9, 42.8 | 0, 0 |
| | `delay`, fixed | 0, 1, 0 | 119, 114, 119 | 35.1, 35.0, 34.6 | 44.7, 48.2, 47.2 | 0, 0, 0 |

By `rust/release/congestion_ab.py` the fixed controller does not pass: its p50
and p95 are lower by less than the spread between legs at 150 Mbps, and no
lower at 40. An earlier build of the same day, the same in these cases, gave
the missing pair at 40 Mbps beside a download: default 30.4 and 31.3 ms,
`delay` 32.3 and 33.2. So the default stays `on`. The 8.0.1 controller does
pass at 150 Mbps beside a download, by giving up half the bitrate, which the
rule does not weigh; on clean Wi-Fi it cut a stream the link carried with ease
and fails. What it cut on were stalls: even on clean Wi-Fi the Retroid's
packets pause for 40 to 64 ms about every two seconds. The low rates beside the
download also come from its pacing, which followed the few packet groups Wi-Fi
delivers slowly: 7.4 to 7.7 ms for a frame to arrive instead of 1.3 to 1.4.
Not measured: the 780M laptop, weak Wi-Fi, a link narrower than the stream, and
a game slower than the stream (simulator only, `abr_sim`).

**The default bitrate controller on a calm picture.** `link_rate_adaptation`
(on by default) cuts on three unrecoverable frames within two seconds, to 0.85
of the delivered rate: a first cut by at most half, one within two seconds of
it as low as 1 Mbps of wire rate. A menu or a calm scene sends a fraction of
the stream's bitrate, so there every cut was the deepest one allowed and
lowered nothing that was sent; probes go up only while the picture moves, so
the lower rate met the game when it moved again and climbed back at 12.5 % a
step. A cut is now held, not made, when it would land at or above what the
stream sent, on average and in the largest frame the loss can have come from
(a frame between the first and the last lost one, or one of the six before
them; the keyframe that repairs the loss is sent because of it and does not
count unless it is lost too). The held rate is remembered for ten seconds as where the next cut
starts. In the controller's unit rig (`rust/core/src/link_rate/tests.rs`: a
33 Mbps stream whose picture needs a tenth of it, three frames lost in a row
per burst), with the hold switched off and on:

| Loss | Bitrate without the hold | With it |
|---|---|---|
| one burst | 33.0 to 16.0 Mbps | no change |
| one burst, then the keyframe that repairs it (three times a full frame), whole or rebuilt by error correction | 33.0 to 16.0 Mbps | no change |
| the same with that keyframe lost too | cut | cut |
| two bursts a second apart | 33.0 to 16.0 to 2.4 Mbps, the lowest it goes | no change |
| a burst every three seconds, three times | 33.0 to 16.0 to 7.3 to 3.4 Mbps | no change; a fourth burst is cut to below what the picture sends |
| every other frame lost, the picture needing 30 % | 33.0 to 16.0 Mbps | held once at half, then cut to below what the picture sends, within two seconds |

Cut as before: with a queue standing in the path, for the PC's own refused
sends, after a failed pacing latch, for a probe step that fails, with a large
frame among or just before the lost ones, and for PyroWave, whose pictures
shrink with every cut. A model only: no device run, and neither an encoder's
output for a calm picture nor the size of a real repair keyframe was measured.
Nor does a log here show this cut in ordinary use: this PC's host logs from
October 2 to November 19 hold 19 link-rate cuts over about 535 stream
configurations, all of them in PyroWave or 200 Mbps test sessions. The rule
comes from reading the controller.

**Adapt error correction, off by default.** `adaptive_fec` let video FEC fall
from the configured 20 % to 5 % after 30 s without loss plus 75 s of decay. In
the default path the encoder's bitrate does not take the parity saved
(`Session::encoder_bitrate` splits the budget only for a client that chose its
own FEC share), so the decay bought less traffic and no picture quality. No run
measured the decayed state: every A/B leg with the host's FEC (October 27,
November 1) lasted 60 s, where it was still at 14 % or more. What the
November 1 run on the Retroid's Wi-Fi did measure is the other mode with no
parity floor: five of six runs lost frames to single packets, and its floor
was then set at 10 %. In the report above, FEC had decayed to 5 to 7 % when a
frame could not be repaired and a keyframe followed. The setting stays, off;
keyframes and repair frames keep the configured percentage either way. Not
measured: adaptive against fixed FEC on a real link that loses packets.

## November 18: a still picture's resend holds the stream rate with arrival pacing (#110)

Issue #110: with the still-picture resend (`minimum_fps_target` at the stream rate) and the default **Frame pacing** `arrival`, a desktop where nothing moved streamed at 170-178 fps on a 180 fps stream. `f35d47144` kept the resend on its slot grid only with Fixed grid pacing; with arrival pacing each resend was due one period after the previous one began (`encoded_at = begin` in `rust/host/src/stream/video/run.rs`), so the loop's wake-up and claim time added up every frame. Both pacings now use `stream_policy::resend_anchor`: a resend less than a period late keeps its slot, a longer stall restarts the grid at the claim (one picture, no burst), and a new picture or a recovery re-encode anchors at its claim as before.

Measured on this PC (RX 7900 XT, 2560x1440 120 Hz monitor), `rust/release/e2e.py` with HEVC at 2560x1440, an isolated test host (`audio_sink_capture_only = true`, its own config and ports; the installed host had no session or pending session, but still held an app from an expired launch, so `e2e.py`'s app guard was bypassed by a wrapper), `minimum_fps_target` at the stream rate, `frame_pacing` at its default. Both arms are `cargo build -p butterpollo --release` executables in the 6.0.0 package, from this change and from `origin/main` at `a8005b7d4`. A whole-monitor capture is not still on a PC in use (WGC delivered 120 fresh frames a second, repeats near 0), so the host captured only a motion_probe window animated at 1 Hz (`output_name = window:<hwnd>/<pid>@\\.\DISPLAY1`): about one new picture a second, everything else resends. One run each; receiver steady fps, receiver interval p99 / max, and the host's 5 s `stream timings` output_fps range:

"After" is the first #110 change alone (`165fbc101`), before `Pacer::resend_at` (below); no stream has run the build with it.

| Stream | Run | Before | After |
| --- | --- | --- | --- |
| 120 fps | 45 s | 115.68 fps, p99 9.27 / max 9.83 ms, host 115.3-115.8 | 120.12 fps, p99 9.11 / max 14.48 ms, host 119.9-120.2 |
| 180 fps | 35 s | 174.44 fps, p99 6.47 / max 10.44 ms, host 173.3-175.3 | 180.11 fps, p99 6.21 / max 7.65 ms, host 178.4-180.2 |

The 180 fps runs exceed the 120 Hz monitor, which a still source does not need (`e2e.py`'s refresh check was bypassed for them). A source below the stream rate, where a resend on the grid falls due about when the next real picture does: the window animated at 60 Hz on a 120 fps stream (30 s each) received 120.00 fps before and after, interval p99 9.83 / 9.77 ms and max 10.75 / 10.29 ms; the host's 5 s source_fps stayed at 60 and repeat_fps at 60 in both, host mean 0.36-0.42 / 0.35-0.39 ms and max 1.50-1.64 / 0.71-1.37 ms. A whole-monitor stream at 120 fps with 120 fresh frames a second (no resends) received 120.07 fps before and 120.12 after (p99 9.77 and 9.93 ms). Added after these runs and not measured on a stream: on its grid, a resend that woke 4 ms late (0.72 of a period at 180 fps) and the next one on time went out 1.6 ms apart, spending two claims' credit, so a new picture half a period later waited past the spacing bound for that credit. Under arrival pacing a resend now waits as a claim would (`Pacer::resend_at`): no closer than the spacing to the last claim, and only with credit left for a new picture a spacing after it. The unit test `resends_on_their_grid_never_come_closer_than_a_claim_nor_hold_back_a_new_picture` models 120 and 180 fps, spacing 0.5 and 0.75, and wake-ups 0.2-4 ms late: a new picture never waits past the spacing bound, two resends never come closer than the spacing, steady lateness keeps 179 of 180 (119 of 120) resends a second. The resend rate is what gives way to uneven wake-ups: in that model, wake-ups of 0.2, 1.5, 4 and 0.6 ms send 158 resends a second at 180 fps with spacing 0.75 and 150 with 0.5 (116 and 108 at 120 fps), and 0.2, 1.5, 2 and 0.6 ms send 179 and 163 (119 and 115). With `resend_at`, the model reaches the table's full rates only with steady wake-ups. The single 14.48 ms max in the 120 fps after run is one interval in 5010. Results and host logs: `C:/src/butterpollo-release/rl110-resend/`.

Not measured: Direct Driver Push, the reporter's capture. By reading only: its source hands over the frames the driver pushes (`take_newest`, `rust/core/src/virtual_output.rs`) and has no resend of its own, so a still desktop there is resent by the same session loop. Also not measured: VRR, the 780M laptop.
## November 18: HDR chroma filtered in light (#130), conversion cost

Issue #130: with HDR on, ClearType text (File Explorer) looked magenta on the device. The host's 4:2:0 chroma filter (`leftChroma` in `rust/windows/src/shaders/color.hlsl`, and PyroWave's 2x2 mean `pyroBlock`) averaged PQ or HLG codes; it now turns each sample back into display light (`chromaLight`: `depq`, or HLG's inverse OETF and the 1000-nit reference OOTF), averages, and codes the mean again (`chromaCodes`). SDR streams take a uniform branch past both curves.

Quality, from the float reference (`image_quality::planes_from_rgb`, decoded with left-sited bilinear chroma), on a row of Segoe UI 9 pt "ill" as Windows ClearType draws it (black on white, SDR content at 200 nits on an HDR desktop): mean light over the row R 155, G 121, B 141 nits against the source's 126, 134, 126 (ΔE ITP 24) when PQ codes were averaged, 1.6 when light is; HLG 16.9 and 1.9 (NumPy model of the same pipeline). Over whole lines of real ClearType text in PQ (light and dark theme, blurred over 5x5 pixels as small text is seen, chroma decoded on the left column), the mean ΔE ITP fell from 12.0 and 13.7 to 3.0 and 4.8; ClearType off measures 0.9 either way, the same text in SDR 4.5 and 7.9. These are offline numbers, not measured on a stream.

Cost: `gpu_color::tests::gpu_420_single_pass_timing` (3840x2160 FP16 and BGRA8 sources, 128 GPU timestamps per run, compute and graphics paths), release build, RX 7900 XT, Adrenalin as installed on 2026-11-18. Blocks A (this change) and B (`color.hlsl` from `origin/main` at `f7728f6c0`) in the order A B A B, two test runs each, so four p50 values a cell; median of the p50s in ms:

| Output | Path | P010 SDR A / B | P010 HDR A / B | PyroWave SDR A / B | PyroWave HDR A / B |
| --- | --- | --- | --- | --- | --- |
| 1920x1080 | compute | 0.260 / 0.259 | 0.261 / 0.260 | 0.076 / 0.076 | 0.093 / 0.091 |
| 1920x1080 | graphics | 0.282 / 0.283 | 0.284 / 0.282 | 0.241 / 0.235 | 0.281 / 0.272 |
| 2560x1440 | compute | 0.347 / 0.346 | 0.403 / 0.412 | 0.197 / 0.199 | 0.241 / 0.237 |
| 2560x1440 | graphics | 0.715 / 0.723 | 0.806 / 0.813 | 0.706 / 0.729 | 0.823 / 0.885 |
| 3840x2160 | compute | 0.192 / 0.196 | 0.307 / 0.310 | 0.105 / 0.111 | 0.186 / 0.184 |
| 3840x2160 | graphics | 0.340 / 0.341 | 0.512 / 0.514 | 0.361 / 0.373 | 0.553 / 0.564 |

Every difference is within the spread of its own runs (up to 0.1 ms on the graphics paths, 0.03 ms on compute): no change measured. A debug-build run earlier the same day had swung by 30 % on shaders this change does not touch (identical bytecode), so only the release ABAB is recorded. Logs: `D:/CodexArtifacts/rl130/logs/r6-*.json`.

Not measured: the 780M laptop, the AMF video converter (`amd_vpe`, which subsamples in hardware and is unchanged), a real stream.

## November 17: a capped path holds its learned rate, and a busy PC is not the network

Field host log of a 4K120 PyroWave stream to a Moonlight client on an Xbox, wired to a mesh node whose wireless backhaul carries about 600 to 650 Mbps (the client sends no link hint): 800 Mbps asked, PyroWave's floor for 4K120 (about 1490 Mbps) above the request. At 599 Mbps sent the control RTT was 8 ms; at 641 to 676 it was 116 to 279 ms and the unrecoverable frame count rose by hundreds in 5 s. Client loss could not lower a stream under its own floor, so it held the request; the host's own socket refusals (`WSAEWOULDBLOCK` 10035), which came in the same seconds, cut it to half, and probes climbed back to 800 within 2 to 33 s: step-downs every 10 to 50 s for the whole session.

The refusal was measured separately (`D:/CodexArtifacts/xbox-pyrowave/probe/probe-summary.txt`, UDP probe on the same PC): while the CPU was fully loaded the socket stayed full 8 ms median, 16 ms p90 and 20 to 58 ms worst. A 950 Mbps pace without a client link hint cost at most 2.7 ms of jitter and no loss, so the 950 Mbps burst cap and the paced send buffer stay.

What changed in `LinkRate`: a stream under PyroWave's floor is cut on client loss, to half its bitrate at most; a second failure within 10 % of the last makes the rate it landed on a learned ceiling, a 5 % step past it (alone) waits 10 s and then twice as long after each failure there, up to 300 s, and loss or queue cuts lower that ceiling; once the path has shown a queue, a step confirms only after its overshoot could have filled that queue (up to 10 s) and while the RTT has not risen 15 ms; a queue that stays after a loss cut is cut; refusals with no client loss and a flat RTT teach nothing. The sender waits for a full socket until a frame period after the frame began (at most 20 ms) or 4 ms after the first refusal, whichever is later, then abandons the rest of that picture.

Simulator (`link_rate/sim.rs`, `field_report`, 5 minutes a run, debug build): cuts / failed probes / share of seconds offered over the link / p95 queue ms / delivered Mbps / lost frames. Main is `origin/main` at `0e4064b3d`; "first build" is the learned-ceiling branch as a worker left it (`bb00db361`), the review's H1 and H2.

| run | main | first build | now |
| --- | --- | --- | --- |
| 4K120 PyroWave 800 on 640 Mbps, 270 ms buffer | 0 / 0 / 100 % / 270 / 641 / 0 % | 1 / 1 / 87 % / 270 / 637 / 0 % | 1 / 5 / 6 % / 28 / 588 / 0 % |
| same, the host's socket refuses frames while the buffer is over 100 ms | 3 / 3 / 27 % / 99 / 610 / 0.11 % | 2 / 10 / 8 % / 52 / 600 / 0.04 % | 2 / 4 / 4 % / 20 / 582 / 0.02 % |
| 1080p120 PyroWave 350 on 200 (no room), 50 ms | 0 / 0 / 100 % / 50 / 200 / 0 % | 1 / 1 / 97 % / 50 / 199 / 0 % | 1 / 6 / 5 % / 21 / 183 / 0 % |
| 1080p60 PyroWave 900 on 500, 50 ms | 1 / 10 / 8 % / 32 / 463 / 0 % | 2 / 10 / 9 % / 33 / 470 / 0 % | 1 / 6 / 6 % / 25 / 458 / 0 % |
| H.26x 75 on 50, 50 ms | 1 / 10 / 24 % / 35 / 48 / 0.31 % | 3 / 9 / 16 % / 35 / 48 / 0.25 % | 1 / 6 / 20 % / 35 / 47 / 0.28 % |
| H.26x 75 on 50, 400 ms buffer | 1 / 0 / 90 % / 390 / 50 / 1.00 % | 1 / 0 / 90 % / 390 / 50 / 1.00 % | 2 / 5 / 7 % / 44 / 46 / 0.18 % |
| 1 GbE, PyroWave 800 | no change, 533 Mbps | same | same |
| 1 GbE, H.26x 80 | no change, 109 Mbps | same | same |
| H.26x 40, link 80, 10 from 20 to 40 s | 2 / 1, back to 90 % 19.3 s after | 2 / 1, 20.3 s | 2 / 1, 18.6 s |
| H.26x 40, link 80, 10 from 20 to 40 s and from 120 to 140 s | 4 / 2, back 19.3 and 17.4 s after | 4 / 2, 20.3 and 19.0 s | 4 / 2, 18.6 and 18.0 s |
| PyroWave 400, link 1000, 150 from 60 to 90 s | 1 / 1, back to 90 % 2.5 s after | 1 / 2, 26.4 s | 1 / 1, 2.6 s |

In the field shape the stream now settles under the path's edge with a short queue, and its failed retries come further apart (on the first row at 28, 69, 113, 163 and 257 s). It delivers less than main on the first rows because main delivered the full path rate at the price of a permanently full 270 ms buffer. The simulator's drop-tail queue never drops the coarse block a frame starts with, so it shows none of the field's unrecoverable frames; the refusing row is the closer shape.

Not run: a real client on the capped path with this build, and an A/B of the frame-long send wait under CPU load.

## November 16: a temporal upscaler for Nightjar, measured offline (not landed)

The question: does a temporal upscaler adapted from Qualcomm's Snapdragon Game
Super Resolution 2, fed only what a decoded stream has, beat SGSR 1 at an
acceptable GPU cost and without an added frame of delay? It does not, so no
app gets it. Everything below is offline, on this PC's CPU; nothing ran on a
GPU, so there are no GPU times. (On 2026-11-17 the `t_detail` variant shipped
anyway as an opt-in value of the upscaling setting, never the default; see the
status table. Counted from its shipped shaders, all six passes read about 43
texels per output pixel at 0.5x and 52 at 0.67x, against SGSR 1's 13 at an
edge: the motion search alone is about 45 reads per stream pixel.)

**Setup.** `client/tools/temporal_upscaler/` (README there; reports and
JSON in its `results/`). Ten self-generated 1280x720 60 fps clips (sub-pixel,
whole-pixel, fast and beyond-search-range pans over a 7680x4320 world of
Mandelbrot, text, `testsrc2`, `sierpinski`, `life` and a zone plate; a moving
object; a static HUD over a pan; `testsrc2`; a Mandelbrot zoom; four hard
cuts). Area downscale as the host's own (`color.hlsl` `resize()`), libx264
`veryfast zerolatency`, no B-frames, one keyframe, one-frame VBV at 0.20 bits
per pixel (2.8 Mbit/s at 640x360, 4.9 Mbit/s at 854x480), decoded, upscaled
to 1280x720 and compared with native. SGSR 1 is a line-for-line port of
`sgsr.frag` at the default sharpness (50). PSNR in dB over RGB, SSIM on luma,
"temporal error" is the mean absolute difference between the output's and
native's frame-to-frame luma change (0-255); under motion it also tracks each
frame's spatial error. The synthetic content is dense, so absolute PSNR is low
for every method; compare columns, not the numbers with other entries. Tuning
probes used pan_slow, static, object and hud; the other six clips are held
out.

**The temporal upscaler.** Motion per 8x8 stream block from hierarchical
block matching on the decoded luma (quarter-resolution search +-4 texels and
last frame's vector, +-1 at half and full resolution, parabolic sub-pixel
fit); a match confidence (residual against block contrast) in place of SGSR
2's depth-edge term; zero jitter; history reset when mean confidence falls
under 0.25.
Upscale: SGSR 2's 2-pass upscale pass with SGSR 1's output as the current
estimate, Catmull-Rom history in half floats. About 40 texture fetches per
output pixel at 2x against SGSR 1's 13. Variants: `t_detail` accumulates
bilinear and adds SGSR 1's edge detail on the way out; `t_accum_sharpen`
accumulates bilinear and sharpens on the way out.

Means over the ten clips (PSNR / SSIM / temporal error) and the change
against SGSR 1 per clip:

| 0.5x (640x360) | All clips | vs SGSR 1, mean / worst clip |
|---|---|---|
| bilinear | 19.24 / 0.7914 / 14.18 | -0.35 / -0.86 |
| SGSR 1 | 19.59 / 0.8048 / 13.32 | |
| temporal | 18.41 / 0.7732 / 14.69 | -1.18 / -1.86 |
| temporal, zero motion | 16.44 / 0.6722 / 18.70 | -3.15 / -5.41 |
| t_detail | 19.03 / 0.7900 / 14.00 | -0.56 / -0.89 |
| t_accum_sharpen | 18.98 / 0.7941 / 14.31 | -0.61 / -1.08 |
| 4-frame fusion (below) | 19.18 / 0.8035 / 13.86 | -0.41 / -1.15 |

| 0.67x (854x480) | All clips | vs SGSR 1, mean / worst clip |
|---|---|---|
| bilinear | 20.39 / 0.8390 / 12.16 | -0.65 / -1.24 |
| SGSR 1 | 21.04 / 0.8562 / 10.96 | |
| temporal | 19.42 / 0.8161 / 12.98 | -1.62 / -2.75 |
| t_detail | 20.52 / 0.8455 / 11.64 | -0.52 / -1.03 |
| t_accum_sharpen | 20.01 / 0.8439 / 12.10 | -1.03 / -2.21 |

On five clips (pan_slow, static, object, hud, cuts) at 0.5x with a bicubic
downscale, the temporal upscaler is -1.27 dB against SGSR 1 (`t_detail`
-0.56); through H.264 at 0.08 bits per pixel (1.1 Mbit/s) -0.84 dB
(`t_detail` -0.35).

No variant of the temporal upscaler beat SGSR 1 on PSNR on any clip. Its
temporal error is lower than SGSR 1's only on the static clip (0.33 against
0.46, 0.18 with zero motion) and the Mandelbrot zoom (21.73 against 21.85),
and `t_accum_sharpen`'s on testsrc2 at 0.5x (0.98 against 1.00). On the static
clip x264 refines the picture over many frames, so the newest frame is always
the best one and history drags in older, worse frames.

**With exact motion** (the seven clips whose motion is known): the temporal
upscaler is -0.23 dB (0.5x) and -0.48 dB (0.67x) against SGSR 1;
`t_accum_sharpen` +0.16 dB at 0.5x (worst clip -0.02) and +0.02 dB at 0.67x,
where the six moving clips average +0.31 dB and the static one loses 1.71 dB
to its output sharpening overshooting (Laplacian energy above native's). So
even perfect motion leaves a recursive, jitter-free accumulator about level
with SGSR 1 at 2x, where every output pixel sits at the same distance from its
input samples in every frame, so the current frame never counts more where it
is better sampled, and resampling the history each frame softens it.

**What history could gain at best** (`harness.py bound`, pan_slow only,
exact global motion, every past sample splatted onto the world grid, Gaussian
reconstruction and an unsharp mask, best of a sweep): +4.8 dB over SGSR 1
un-encoded (area), at least +1.5 dB through H.264 at 0.20 bits per pixel and
+0.4 dB at 0.08 (both optima at the sweep's strongest unsharp mask, so possibly
more). A whole-pixel pan (pan_int) gains nothing (-0.65 dB): without jitter or
sub-pixel motion there are no new sample positions.

**Fusing the last frames** instead of a recursive history (`harness.py
fusion`, 16 fetches per earlier frame per output pixel). On pan_slow, best of
a sweep per setting: exact motion +0.66 dB (4 frames) and +1.08 dB (8 frames)
over SGSR 1 at 0.20 bits per pixel, +0.28 and +0.40 at 0.08. The block
matcher's per-block vectors give -0.07 dB with 4 frames. The median of each
frame pair's
vectors, right for a pure pan, gives +0.65 dB, as good as exact motion. But one
fixed setting across all ten clips (4 frames, median vector, 0.35 px kernel,
difference weighting, unsharp 1.0; 64 fetches per pixel and three motion
passes) loses 0.41 dB on average (table above): pan_int -1.15, pan_vfast
-1.11, static -0.74, best testsrc2 +0.16; with exact motion the seven
motion clips lose about the same (-0.57 against -0.54 dB).

**Decision.** Not shipped. The SGSR 2-shaped recursive upscaler only draws
level with SGSR 1 even with exact motion, and loses 0.5 to 1.6 dB with the
motion we estimate. Multi-frame fusion gains only on sub-pixel pans, where a
global motion estimate suffices, and loses elsewhere at about seven times
SGSR 1's fetches. The reports, bounds and fusion results are in
`client/tools/temporal_upscaler/results/`; `harness.py prepare` and `run`
reproduce the rest.

## November 16: virtual display refresh and a capped game's frame spacing

A Shield TV report showed a game capped at 60 fps by RTSS arriving in uneven
pairs: at the 2x virtual display (120 Hz) its present intervals came as 8 and
25 ms, at 4x (240 Hz) as 12.5 and 21 ms, in waves minutes long. A game's
frame becomes visible only at the display's next refresh, and the cap's timer
drifts against the display's, so while the cap's phase sits on a refresh edge
the frames land alternately one slot early and one late. At 1000 Hz a frame
waits at most 1 ms. This run measured that on our own hardware.

**Setup.** Host: Rubylight 4.6.0 release package, an isolated host run as
SYSTEM (own profile and port, `virtual_display_layout = extended`, physical
displays untouched), RX 7900 XT, AMF HEVC 1080p60 at 30 Mbps requested,
direct driver push capture (`capture=auto` -> `idd-push`), the automatic
60 fps RTSS cap on (`limiter_rate=60`). Client: Nightjar 5.6.0 on the 780M
laptop, fixed refresh (no VRR), V-Sync on. Picture: `motion_probe`
at 60 Hz on the virtual display, paced by a high-resolution waitable timer and
presenting with `Present(1, ...)`, as a capped game with V-Sync does
(`rust/windows/examples/motion_probe.rs`). One 300 s leg per setting, in the
order 2x, 4x, 1000 Hz, the first 30 s left out. Host present times are
`host_present_us` in the client's timing CSV (the driver's push time).

| Virtual display refresh | Display mode | Intervals more than 4 ms off 16.67 ms | Intervals over 20 ms | 10 s buckets with one | Present to sent, median / p99 | Encode, median / p99 | Frames dropped at the client |
|---|---|---:|---:|---:|---|---|---:|
| 2x (`legacy`) | 1920x1080@120 | 0.23 % | 18 | 6 of 27 | 2.79 / 7.79 ms | 2.35 / 3.13 ms | 3 |
| 4x (`enabled`) | 1920x1080@240 | 2.22 % | 215 | 19 of 27 | 2.88 / 12.37 ms | 2.45 / 3.08 ms | 4 |
| 1000 Hz (`vrr`) | 1920x1080@1000 | 0.04 % | 4 | 3 of 27 | 2.74 / 4.67 ms | 2.28 / 2.92 ms | 3 |

- At 4x the 12/13 and 20/21 ms bins (95, 120, 35 and 139 intervals) are the
  report's pattern, and its gaps over 20 ms came and went across the whole
  run (per 10 s: 0, 0, 19, 5, 11, 0, 0, 0, 9, 24, 0, 11, 3, 4, 11, 22, 20, 14,
  16, 23, 9, 7, 3, 1, 0, 3, 0).
- At 2x the 8/25 ms pairs were present but rare (16 at 8-9 ms, 14 at
  24-25 ms), mostly in the first minute; far fewer than in the report (about
  1,200 in a 292 s run). The probe's exact 60.000 fps timer, its vsynced
  present and the report's 4.4.0 host are possible reasons; no 59.94 fps cap
  or unvsynced game was run.
- At 1000 Hz the presents fall in 15/16/17 ms bins (220 / 5,325 / 10,473;
  mean 16.65 ms), the 1 ms quantization of a 60 Hz source; no waves.
- The host's claim wait was the same at every rate (median of the 5 s means
  0.03 ms at 2x and 1000 Hz, 0.04 ms at 4x), where the
  [October 15 round](performance/2026-10.md#october-15-display-driver-and-frame-push-refactor)
  found 0.65 against 0.08 ms. That round also found 1000 Hz about 1 ms slower
  from render to received at 60 fps; this run did not measure render to
  received (that round's harness, `cases-refresh.ps1`, is gone), so the wait
  from the game's render to the driver's push at 1000 Hz stays unmeasured.
- Windows applied 1000 Hz at 3840x2160 and 2560x1440 (30 s legs, the host
  log's `virtual display mode applied ... actual=...@1000.000`), and 240 and
  120 Hz at 3840x2160.

Not measured: GPU and CPU load, real games, a game without V-Sync, NVIDIA,
ABBA order or a second rep. 1000 Hz became the default with this run, and a
display that refuses the refresh it asks for and keeps a slower one at the
right size now asks for the fastest one it offers below it (`refresh_retry`).
Artifacts: `D:\CodexArtifacts\vdrefresh-ab-results\` (`report.md`, per-leg
CSVs and host logs, `followup\` for the 4K check).

## November 15: AMF slice output through the frame pool

With slice delivery on, each slice AMF returned was copied into a new heap buffer, and a frame joined from its slices (a keyframe) grew a new one by doubling. Both now come from the frame pool the whole-frame path already uses, and a joined frame starts in a buffer of the last one's size. Fixture: RX 7900 XT and Ryzen 7 5800X3D, isolated test host on loopback, the independent receiver with D3D11VA, HEVC 3840x2160 at 60 fps and 80 Mbps, slices delivered (4 blocks), `e2e.py --record` with 20 keyframe requests in 30 s (keyframes of 410 to 420 kB), two runs per arm. A = main at `d3f3831cb`, B = A with the change. Times in ms.

| | A | A | B | B |
| --- | --- | --- | --- | --- |
| Encode, median / p95 / p99 | 6.13 / 6.29 / 6.41 | 6.12 / 6.28 / 6.40 | 5.92 / 6.27 / 6.40 | 6.14 / 6.28 / 6.46 |
| Host total, median | 6.58 | 6.56 | 6.46 | 6.61 |
| End to end, median | 10.91 | 10.88 | 10.82 | 10.98 |
| Keyframes: encode, median | 6.61 | 6.61 | 6.42 | 6.67 |
| Keyframes: encoded to first packet, median | 0.36 to 0.43 | 0.38 to 0.39 | 0.40 to 0.44 | 0.39 to 0.40 |
| Keyframes: first to last packet, median | 4.5 to 4.8 | 4.6 to 4.7 | 4.4 to 4.8 | 4.6 |
| Keyframe requests answered and decoded | 20 / 20 | 20 / 20 | 20 / 20 | 20 / 20 |
| Host page faults per second after the last keyframe, median | 2,138 | 2,132 | 2,137 | 2,131 |

No stage differs beyond run-to-run spread, and the page-fault rate is the same with and without keyframes in the second on both arms: at this size the heap already reused the freed blocks. The change is kept because it removes an allocation per slice and the doubling of a joined keyframe, not for a measured gain. A keyframe's present-to-sent total has two modes here (about 12 ms, and 17 to 26 ms) on both arms: the higher one is a picture that waited 8 to 12 ms for its claim when the request arrived mid-period, so the share of each mode in a run of 20 says nothing about this change.

## November 12: Nightjar on Linux, HDR output under gamescope and VA-API pictures that go through memory

A report of a 4K120 AV1 HDR stream to a mini PC with a mobile Radeon under gamescope: Nightjar showed 84 of 121 pictures a second, each taking 11.6 ms to draw, where moonlight-qt showed them all. Not reproduced: no Radeon runs Linux here, and the report has no log. Two paths that fit it were measured and changed. Kept: under gamescope an HDR stream presents as HDR10 PQ where the swapchain offers it, as on a desktop (`NIGHTJAR_GAMESCOPE_PQ=0` keeps scRGB first), and a VA-API stream whose pictures cannot be mapped into the GPU renderer's Vulkan images is decoded with Vulkan video on the renderer's device where that decodes it, instead of each picture being read back and uploaded (`NIGHTJAR_UNMAPPED_VULKAN_VIDEO=0` keeps VA-API through memory).

Release build of Nightjar desktop against FFmpeg 8.1.2 in an Arch container on a NUC with an Iris Plus 655 (Mesa 26.2.6, iHD 26.3.5), under headless gamescope 3.17.0 at 3840x2160 with `--hdr-enabled --hdr-debug-force-support`, HEVC Main10 at 80 Mbps from an isolated 3.11.10 host that captured a still desktop, so about 20 pictures a second arrived: these are costs per picture, not what a 60 or 120 fps stream holds. 40 s per run with the first 5 s discarded, single runs, about 690 pictures each. Times in ms, p50 / p95. Decode runs from the decoder's input to its picture, which for VA-API includes the wait for the surface, while Vulkan video hands its picture on before the GPU has decoded it, so its decode time is not comparable; the stream health's display p95 (picture to present) is given for it below. Draw runs from the presenter's start on a picture to the return of its present call.

| Arm | Decode | Draw |
| --- | ---: | ---: |
| scRGB (`NIGHTJAR_GAMESCOPE_PQ=0`), pictures mapped | 6.47 / 9.09 | 2.16 / 2.56 |
| HDR10 PQ, pictures mapped | 6.41 / 8.37 | 1.94 / 2.39 |
| scRGB, overlay on | 6.44 / 8.83 | 2.40 / 2.87 |
| HDR10 PQ, overlay on | 6.51 / 9.24 | 2.40 / 2.86 |
| HDR10 PQ, VA-API through memory (`NIGHTJAR_VAAPI_VULKAN_MAP=0`) | 40.12 / 52.38 | 9.55 / 11.48 |
| HDR10 PQ, Vulkan video in its place (with `NIGHTJAR_UNMAPPED_VULKAN_VIDEO=1`, `ANV_DEBUG=video-decode`) | 1.25 / 1.50 | 2.42 / 3.46 |
| HDR10 PQ, Vulkan video first | 1.23 / 1.54 | 2.39 / 3.18 |

- **Through memory is the expensive path.** A 4K 10-bit picture is 25 MB; mapping and uploading it cost 34 ms more in the decoder and 7.6 ms more at the draw than the mapped picture (32.47 / 48.43 and 9.80 / 12.38 in a second run), and the stream's health check named the decoder. The draw alone, 9.6 to 11.5 ms, is longer than a frame at 120 fps, and is what the report showed. With Vulkan video in VA-API's place the draw is 2.4 ms. The stream health's decode and display p95 were 1.5 and 18.9 ms for it, 7.4 and 3.0 ms for mapped VA-API and 41.9 and 14.2 ms through memory: Vulkan video is far ahead of memory and behind mapped VA-API, which stays first where its pictures map.
- **PQ against scRGB is a small gain on the client.** A frame of only the picture is drawn 0.22 ms sooner as PQ (one pass into a 10-bit image); with the overlay on, the two are the same. Headless gamescope scans nothing out, so what gamescope does with an fp16 scRGB surface against a PQ one, on a display, was not measured.
- **Not measured:** AV1 (this GPU does not decode it), a Radeon, 60 or 120 pictures a second, a gamescope that drives a display, and why a mapping is refused on the reporter's PC (the log line `VAAPI pictures go through memory to the GPU renderer: <why>` says).
- Arch's FFmpeg (9.0.2) has libavutil 61, whose Vulkan structures Nightjar did not know, so a build against it mapped no VA-API picture and logged why; the release packages bundle FFmpeg 8.1.2. Nightjar now knows 61's layout too. Built against Arch's FFmpeg 9.0.2 on the same rig: VA-API pictures are mapped and sampled in place (draw 2.12 / 2.91 at 1080p SDR, 1.67 / 2.18 at 4K HDR10), Vulkan video decodes (`NIGHTJAR_VULKAN_VIDEO_GPU_FIRST=1`: decode 0.89 / 1.33, draw 1.80 / 6.38) and stands in for an unmapped VA-API stream (decode 1.18 / 2.28, draw 2.62 / 11.74). Vulkan video's pictures are still copied on the GPU, not sampled in place, and its display p95 was 17 ms against 3 ms for mapped VA-API in these runs.
- **What gamescope does with the two, from its source, not measured.** `CDRMBackend::Present` (gamescope master, `src/Backends/DRMBackend.cpp`) composites every frame whose layer is not HDR10 PQ while HDR output is on, unless the kernel's amdgpu exposes the plane colour properties `AMD_PLANE_CTM` and `AMD_PLANE_BLEND_TF`; with them either colour space can be scanned out. A single HDR10 PQ layer is scanned out directly on both. moonlight-qt's Vulkan renderer hints the swapchain to the frame's own colour space, so it presents an HDR stream as PQ. On a kernel without those properties, a 4K scRGB frame composited on a mobile Radeon for every picture fits the report as well as the path through memory does.

**OpenGL against the GPU renderer for 8-bit SDR** (the same rig, headless gamescope without HDR, HEVC at 60 fps from a still desktop, so 25 to 50 pictures a second; one 40 s run each, the first 5 s dropped; p50 / p95 in ms). Asked: should the GPU renderer be the default on Linux. Kept: Automatic still starts on OpenGL and takes the GPU renderer for what needs it (HDR, 10-bit, 4:4:4, PyroWave, upscaling), which is also moonlight-qt's split (EGL for 8-bit, Vulkan for 10-bit).

| Arm | Decode | Draw | Display p95 |
| --- | ---: | ---: | ---: |
| 1080p, OpenGL (VA-API as DMA-BUFs) | 1.72 / 3.47 | **0.48 / 0.63** | 1.1 |
| 1080p, GPU renderer (VA-API mapped, sampled in place) | 1.77 / 2.36 | 2.21 / 2.89 | 3.7 |
| 4K, OpenGL | 5.04 / 8.02 | **0.61 / 0.73** | 1.2 |
| 4K, GPU renderer | 5.14 / 9.72 | 2.21 / 2.67 | 3.5 |

The GPU renderer's draw costs the same 2.2 ms at 1080p and at 4K: a fixed cost per picture, not the picture's size. At 4K, where both arms decoded about the same number of pictures (1019 and 1036), the process used 5.69 s of CPU time on OpenGL and 6.36 s on the GPU renderer over 40 s. About half of it is gamescope's Vulkan layer: with the layer off for the run (`ENABLE_GAMESCOPE_WSI=0 DISABLE_GAMESCOPE_WSI=1`, 1080p, two runs each, alternating) the draw was 0.99 / 1.21 and 1.03 / 1.33 against 2.15 / 2.95 with it. Every Vulkan client under gamescope goes through the layer, and HDR needs it; the OpenGL renderer does not. Where in the layer the time goes was not found: for an X11 window it asks the X server about the window on every present (`canBypassXWayland` in `layer/VkLayer_FROG_gamescope_wsi.cpp`), but as a Wayland client of gamescope (`--expose-wayland`, `SDL_VIDEO_DRIVER=wayland`), which skips that, the draw was the same (2.13 / 2.94 SDR, 2.00 / 2.40 at 4K HDR10 against 1.95 / 2.38 on X11). Not measured: a Radeon, a display.

**The overlay on an HDR10 output (nightjar issue 104).** A report from a Radeon 760M mini PC (CachyOS, KDE on Wayland, a 3840x2160 144 Hz display with HDR and VRR, AV1 10-bit at 4K 120) had Nightjar show 84 of 121 pictures a second with Render at 11.57 ms where Moonlight showed 119.5. Its log names the path: `window target: 0 of 826 presents drawn straight into the swapchain, 826 through the back buffer`. The statistics overlay was on, and on a PQ output a frame with the overlay, a toast or the stream menu went through SDL's RGBA16F back buffer and its full-screen PQ pass, because SDL's own draws write linear light: at 4K two more full-screen passes over 16-bit float for a few lines of text. Egui's meshes now get a render state of Nightjar's own whose fragment stage does SDL's textured draw and then the present's encode (`ui_pq.hlsl`, `stream/ui_pq.rs`), so those frames take the swapchain image and the one pass too.

Measured on the NUC (Iris Plus 655, headless gamescope 3.17.0, HEVC Main10 at 3840x2160, 120 asked, FFmpeg 9.0.2, VA-API pictures sampled in place), 40 s runs, two each, `intel_gpu_top -J` beside each: the render engine's busy share and the memory controller's traffic, per picture shown. How many pictures the PC sent was whatever its display showed during a run, so the per-picture columns are the comparison, not the first one.

| Build, overlay | Shown per second | Straight into the swapchain | Render engine a picture | Memory traffic a picture |
| --- | ---: | ---: | ---: | ---: |
| Before, off | 78.7, 66.9 | 2754 of 2890, 2358 of 2525 | 6.22, 6.61 ms | 84, 95 MiB |
| Before, on | 78.7, 52.6 | 0 of 3240, 0 of 2057 | 8.45, 9.27 ms | 115, 137 MiB |
| After, off | 115.4, 120.0 | 4551 of 4553, 4767 of 4769 | 6.57, 6.49 ms | 81, 81 MiB |
| After, on | 111.1, 109.1 | 4482 of 4484, 4408 of 4410 | 6.82, 6.59 ms | 84, 83 MiB |

The overlay cost 2.2 to 2.7 ms of the render engine and 31 to 42 MiB of memory traffic a picture; it now costs 0.1 to 0.3 ms and 2 to 3 MiB. The engine's time includes gamescope's own composite, and the traffic is the whole machine's (the decode too). No draw of SDL's own was dropped in any run. The overlay's text has the same PQ codes in gamescope's screenshot before and after (585, 585, 590 of 1023). Its translucent panel now blends between encoded values, as a desktop blends sRGB, where the back buffer blended linear light. Not measured: a Radeon (the report's own machine), a display, and the stream menu's look over a picture.

**What Render counts.** The overlay's Render ran from the first look at a picture to the return of the present call, so it held whatever the call waited for: the refresh with V-Sync, gamescope's layer, a compositor or a GPU that is behind. It now ends where the present call is issued, and the call has its own line, Present wait. The report's 11.57 ms held the present call, in which the back buffer's passes ran; how the two shares split there is not known. The statistics CSV's render column and the health report follow the new Render.

**FFmpeg 9.0.2 in the Windows and Linux packages.** The decode-only FFmpeg both packages ship is 9.0.2 instead of 8.1.3 (libavcodec 63, libavutil 61). Built on this PC (MSYS2 UCRT64) with Moonlight's HEVC 4:4:4 patch, whose one changed context line was the only adaptation, and on the NUC (Arch container) with the V4L2 P010 patch, whose test passes; Nightjar built, packaged and passed its tests against both (1937 on Windows, 1906 on Linux), and the runs above are the Linux build.

**Vulkan video pictures stay copied.** Tried: sampling a Vulkan video picture where the decoder wrote it, instead of copying its two planes into the presenter's images (`vulkan_video::Planes::copy`). Each plane of the decoder's two-plane image was wrapped as an SDL texture (a view with the plane's aspect), and the renderer took the picture from the decoder only around each of SDL's submits: the acquire queued right before the submit, the release right behind it and ahead of the present, the frame's semaphore and layout kept the way FFmpeg and libplacebo keep them. Measured on the NUC (Iris Plus 655, ANV with `ANV_DEBUG=video-decode`, Vulkan video first, headless gamescope 3.17.0, HEVC Main10 at 3840x2160, 120 asked, FFmpeg 9.0.2), one binary with `NIGHTJAR_VIDEO_SAMPLE_PICTURES=0` as the copy side, 40 s runs, two each, `intel_gpu_top -J` beside each:

| Route | Shown per second | Decoder input to output (p50 / p95) | Render engine a picture | Memory traffic a picture | Present drops |
| --- | ---: | ---: | ---: | ---: | ---: |
| Sampled in place | 81.8, 81.4 | 9.35 / 9.98, 9.37 / 10.30 ms | 8.82, 9.26 ms | 67, 69 MiB | 11, 9 |
| Copied | 56.0, 112.7 | 0.71 / 7.00, 0.54 / 0.70 ms | 9.97, 8.58 ms | 101, 75 MiB | 0, 0 |

The picture is the decoder's reference for the next frame, and the renderer needs it in another layout, so the next decode waits on the GPU until the frame that draws the picture has run: a whole 4K frame on this GPU, where the copy gives the picture back after one blit. FFmpeg's send then waits for that decode a frame later (`send 9.34 / 9.94` in the decode stages, against the usual fraction of a millisecond). The render engine's time for a picture did not fall (its share holds gamescope's composite, spread over the pictures shown, so runs at different rates compare loosely), and memory traffic fell by 6 to 8 MiB a picture against the run at 112.7. The copy stays and the experiment was not merged, not as a setting either: the wait is the cost of drawing a frame, the copy at most that of reading the picture once more, so a slow GPU loses more than it saves and a fast one has nothing to save. A decoder with separate output and reference images would not wait; FFmpeg uses them only where the driver cannot share one. The experiment's record: its patch and the runs are under `D:\CodexArtifacts\gspq-ab\vks-1`.

An earlier pair had pointed at the copy: VA-API pictures sampled in place took 6.66 and 6.29 ms of the render engine a picture (63.1 and 120.2 shown a second), Vulkan video copied 8.43 and 8.28 ms (82.8 and 113.2). The 1.8 to 2.0 ms between them are not the copy, then; what they are (Vulkan video's own decode on this driver is the candidate) is not separated. Not measured: NVIDIA, where Vulkan video is the route by default, and a Radeon.

## December 22: Nightjar's own VA-API decoder against FFmpeg's

Asked: does native decoding hold its own on two devices (the decode half of gate M4 in [the parity plan](../docs/designs/30-r71-parity.md)). `nightjar --check-decoders`, release build, FFmpeg 9.1: the bundled 1080p clips at 60 pictures a second, FFmpeg, native, native, FFmpeg in turn, from handing over a picture until the GPU has finished it, key frames left out. p50 / p95 / p99 in ms.

| Device | Codec | Native | FFmpeg |
| --- | --- | ---: | ---: |
| Iris Plus 655, iHD 25.2.3, idle (460 pictures each) | H.264 | **1.85 / 2.69 / 3.86** | 1.98 / 2.85 / 4.17 |
| | HEVC | **1.98 / 2.70 / 3.95** | 2.25 / 2.93 / 4.18 |
| Radeon 780M, Mesa 26.3.2, `lowlatencydec` (median of six runs, 2760 pictures each) | H.264 | **1.23 / 2.59** / 5.14 | 1.29 / 2.74 / **4.37** |
| | HEVC | **1.59 / 3.34 / 5.19** | 1.65 / 3.41 / 5.53 |
| | AV1 | **1.67 / 3.52 / 6.41** | 1.70 / 3.76 / 6.96 |

The Radeon's PC was building at a load of 48 to 110 during the runs, which shows in the tails: over ten runs its H.264 p99 was better natively in five. AV1 waits for a second GPU that decodes it. Not measured: a whole stream, 4K, 120 pictures a second, 10-bit.

## November 11: what a full optimization review left

Five read-only reviews (host capture and encode; host send, audio and input; Nightjar's protocol crate; Nightjar desktop; Nightjar Android) listed what remained after the November 10 work, each checked against this file first. Everything was built, measured where our hardware reaches, and kept only if it measured no worse. Host fixtures: B = this batch's package, A = the Rubylight 3.11.8 package; RX 7900 XT and Ryzen 7 5800X3D, isolated test host on loopback, the independent receiver with D3D11VA, `e2e.py --record --skip-first 5`, 45 s per run, ABBA. Times in ms, median / p95 / p99. Device runs used the 780M laptop (Nightjar desktop on Windows) and the NUC (Iris 655, Nightjar desktop under headless sway), both against an isolated host on the PC.

**Host send path.**

| Fixture | Arm | Encoded to first packet | Present to last packet |
| --- | --- | --- | --- |
| H.264 2560x1440x120, 16 recovery keyframes, keyframes only | A | 0.447 / 0.507 / 0.587 | |
| | B | **0.411 / 0.446 / 0.513** | |
| HEVC 3840x2160x60, 500 Mbps, all frames | A | 0.423 / 0.485 / 0.520 | 18.14 / 18.80 / 19.33 |
| | B | 0.409 / 0.488 / 0.641 | 18.75 / 25.03 / 26.81 |

The H.264 keyframe header rewrite (`h264_reference_recovery`) no longer scans the whole picture byte by byte: keyframes reach the first packet 0.04 ms sooner at p50 and 0.06 ms at p95. HEVC's POC rewrite and the H.264 rewrite fill pooled frame buffers, and the video sender pools single FEC blocks (16) instead of whole frames, so a block-by-block frame beside a whole one no longer frees and reallocates its shard buffers. At 4K HEVC the first packet is 0.01-0.02 ms sooner per run. Present to last packet is bimodal at this size in both arms (an earlier round had A at 18.20 / 25.60 and B at 18.21 / 25.85), so the p95 difference above is run to run, not the change. A review found that the first build left the loop's unused last block out of the pool; fixed before these runs.

**FEC parity** (`butterpollo-protocol-performance`, Rust median in µs, 3 ABBA rounds on the 5800X3D, every byte checked against the nanors reference). A kernel restructured like ISA-L's `gf_Nvect_dot_prod` (several rows' sums kept in registers across sources) measured 17-26 % slower and was dropped: 192 + 39 at 1416 bytes went from 172 to 217, 96 + 20 from 44 to 52, 32 + 7 from 5.2 to 6.2. Kept: the original kernel with 16- and 8-byte steps before the per-byte tail (AVX2 and GFNI).

| Data + parity, 1416-byte shards | A | B |
| --- | --- | --- |
| 32 + 7 | 5.74 | **4.83** |
| 96 + 20 | 52.85 | **47.64** |
| 192 + 39 | 209.2 | **187.3** |

These ran while device builds loaded the CPU, so the larger cases' ranges overlap; the direction held in every round. The probe gained 1040- and 1408-byte cases.

**Short first FEC block (not kept).** Making a spare block into a 32-shard block 0 for whole frames: HEVC 4K60 500 Mbps encoded to first packet 0.417 / 0.505 off against 0.414 / 0.507 on. Frames that large already go block by block (`video_send_early_blocks`), so the option was removed.

**NVENC reference invalidation.** The drain before an invalidation waits on the oldest frame's output fence or completion event instead of 1 ms sleeps; a written frame whose lock stays busy still pauses rather than spins. Unit tests only.

**Nightjar desktop on Windows** (780M laptop, timing CSV after 5 s, ABBA). PyroWave, D3D11 4:4:4 and planar pictures are drawn straight into the back buffer instead of through a full-size RGBA64 float texture that SDL then copies. `NIGHTJAR_DIRECT_PLANES=0` is the A side.

| Fixture | Arm | Decode to present (two runs) | Presenter CPU |
| --- | --- | --- | --- |
| PyroWave 2880x1800x120 | A | 0.46 / 0.72, 0.44 / 0.55 | 0.18-0.19 |
| | B | **0.39 / 0.50, 0.39 / 0.49** | **0.06-0.07** |
| PyroWave 4:4:4 1920x1080x120 | A | 0.45 / 0.59, 0.48 / 0.72 | 0.19 |
| | B | **0.40 / 0.49, 0.40 / 0.50** | **0.07** |
| HEVC 1080p120, `NIGHTJAR_D3D11_BIND=1` | bind | 0.30 / 0.43, 0.29 / 0.38 | |
| | copy | 0.32 / 0.42 | |

Binding the D3D11VA picture directly on AMD measures the same as the copy, so the Intel-only default stays. The laptop's D3D11VA refuses HEVC 4:4:4, so the D3D11 4:4:4 surface path was not measured there.

**Nightjar desktop on Linux** (NUC, HEVC Main10 3840x2160x60, GPU renderer, V-Sync pacing, ABBA). VA-API pictures are sampled where they were decoded instead of copied into the presenter's planes. `NIGHTJAR_VIDEO_SAMPLE_PICTURES=0` is the A side; NVDEC and Vulkan video still copy.

| Arm | Decode to present | Present to glass | Receive to present |
| --- | --- | --- | --- |
| A (copied) | 1.95 / 2.50, 1.98 / 2.60 | 1.67 / 2.96, 1.66 / 3.64 | 10.89 / 12.34, 10.93 / 12.42 |
| B (sampled) | **1.63 / 1.95, 1.60 / 1.94** | **1.09 / 1.55, 1.08 / 1.93** | 10.44 / 13.34, 10.36 / 13.13 |

Screenshots of both arms are clean. B's receive-to-present p95 sat 1 ms higher in both runs while its medians and present stages are lower. Every run logged `UDP_GRO is on` (video receive coalescing on Linux and Android, from the same batch). The NUC's Arch container ships libavutil 61, which this build doesn't support, so VA-API there falls back to pictures through memory.

**Linux V-Sync queueing (not built).** On Windows, V-Sync that stopped queueing gained 30 ms at the median (November 6). On the NUC (1080p60 HEVC, OpenGL renderer, V-Sync on) decode to present was 2.59 / 5.87 and 2.92 / 13.16 against 0.79 / 1.02 with V-Sync off: about 2 ms at the median, not a queued refresh. So neither a non-blocking Linux present nor the input-during-present change that depends on it was built.

**Built without a device measurement.** Android: PyroWave early chunks reach the decoder through a direct buffer instead of two copies through a Java array (the Retroid wasn't reachable over adb); controller input without a lambda per report; the latency CSV written through a reused buffer; the gyro's screen rotation cached by a display listener; the on-screen stick's base redrawn only when its look changes; the GPU upscaler waiting on its fence (at most 4 ms) instead of polling every millisecond. Protocol crate: the control thread sleeps until ENet's next service (at most 10 ms, as moonlight-common-c does) instead of waking every 5 ms, and late parity for a finished block is dropped before its copy. Desktop: the HDR swapchain answer cached per renderer, the overlay laid out again only when it changes, per-frame allocations removed.

**Dropped unbuilt.** Converting Desktop Duplication frames straight from the duplicated surface would hold DWM's surface through the conversion (the rejected hold experiment's mechanism), and pointer-only frames reuse the copy. HDR statistics every other frame would delay the metadata a frame to save little. WGC helper frame notices through shared memory: the helper's whole path costs 0.06 ms. macOS packed 4:4:4 without the readback: no Mac to check the picture. The upscaler's last pass into the back buffer needs new shader variants for one opt-in path.

## November 10: PyroWave at 1.4 Gbps to a 780M laptop

What two frames in flight on the host's PyroWave encoder (`pyrowave_encode_overlap`), the paced send buffer (up to 8 MB above about 840 Mbps; it sized itself to 3 MB here) and this tree's Nightjar receive and decode changes buy. Frames lost: frame numbers the CSV spans minus frames shown. Host: RX 7900 XT, isolated test host over the LAN (WGC, primary monitor, the desktop with no game), release build of this tree against the Rubylight 3.11.7 package; client: Nightjar desktop on the Radeon 780M laptop (Windows), PyroWave GPU decoder, 3840x2160 at 120 fps, 1.4 Gbps, SDR 8-bit, Nightjar's timing CSV, 40 s per run with the first 5 s dropped. Times in ms, median / p95 / p99; decode is input to output, host processing the video header's value. No encoder hang in any run.

| Comparison | Arm | Runs | End to end | Decode | Host processing | Frames lost |
| --- | --- | --- | --- | --- | --- | ---: |
| Encode overlap | on | 2 | 15.43 / 30.43 / 61.78 · 15.43 / 33.98 / 75.80 | 2.69 · 2.68 | 2.50 · 2.50 | 0 · 0 |
| | off | 2 | 17.69 / 22.95 / 95.25 · 15.23 / 20.50 / 41.10 | 2.69 · 2.71 | 2.40 · 2.50 | 3 · 0 |
| Host | 3.11.7 | 2 | 15.26 / 20.44 / 26.88 · 15.47 / 45.16 / 73.39 | 2.69 · 2.67 | 2.50 · 2.50 | 0 · 0 |
| | this tree, overlap on | 2 | 16.13 / 24.49 / 30.93 · 14.99 / 19.98 / 24.37 | 2.71 · 2.69 | 2.50 · 2.50 | 0 · 0 |
| Nightjar | 4.12.3 | 2 | 15.50 / 48.99 / 135.40 · 15.28 / 20.05 / 28.41 | 2.70 · 2.68 | 2.50 · 2.50 | 267 · 0 |
| | this tree | 2 | 15.54 / 22.15 / 49.37 · 15.27 / 20.00 / 25.51 | 2.67 · 2.70 | 2.50 · 2.50 | 0 · 0 |
| YUV 4:4:4 | this tree | 1 | 16.94 / 27.16 / 64.55 | 3.73 | 2.80 | 0 |

**Overlap off by default.** At 4K120 the encode never held the next frame up (host processing 2.4 to 2.5 ms either way), so a second frame in flight bought nothing, and the tails spread as widely within each arm as between them. It stays a setting for encodes that take longer than a frame. **Send buffer kept.** Neither host lost a frame at 1.4 Gbps on this link, so the larger buffer showed no gain here; it costs nothing at lower rates, which keep 1 MB. **Nightjar unchanged in latency.** The medians match; 4.12.3's 267 lost frames came from one stall in one run (112 fps, 164 ms max) that the second run didn't repeat. 4:4:4 decodes in 3.7 ms against 2.7 ms for 4:2:0 (4.0 to 4.1 ms against 2.7 ms in earlier runs the same day).

## November 8: sending, FEC and AMF output after 3.9.0

What the new sending, error-correction and AMF output changes buy, and what their defaults should be. RX 7900 XT and Ryzen 7 5800X3D, B = release build of rlperf-int at bbf29cb7e, A = the Rubylight 3.9.0 package. Isolated test host on loopback, the independent receiver, `e2e.py --record --skip-first 5`, 45 s per run, ABBA; switches compared within B. Times in ms, median / p95 / p99: first packet (first sent after packetizing) and present to last packet from the timing record, end to end from the receiver (it ends when decoding ends). Host CPU is the test host's CPU time over 30 s of steady stream, in % of one core. No encoder hang and no AMF warning or error in any run.

**Block by block (`video_send_early_blocks`, on).** It now also hands H.264, HEVC and AV1 frames on the dedicated sender to an idle sender one FEC block at a time, and PyroWave does it again. Four runs per fixture. HEVC and AV1 at 4K used `--noise-height 720` for frames of about 790 KB, the receiver's D3D11VA decoder (software decoding couldn't keep 4K at 60 fps) and `video_slice_delivery = off`, so whole frames went through the sender thread, as every run logged; PyroWave paced at 950 Mbps.

| Fixture | Arm | First packet | Present to last packet | End to end | Host CPU |
| --- | --- | --- | --- | --- | ---: |
| PyroWave 1080p60, 400 Mbps | on | **0.135 / 0.167 / 0.203** | 3.69 / 4.24 / 4.64 | 7.19 / 7.89 / 8.35 | 16.2 |
| | off | 0.178 / 0.237 / 0.296 | 3.64 / 4.34 / 4.72 | 7.16 / 7.98 / 9.11 | 15.0 |
| PyroWave 4K60, 600 Mbps | on | **0.231 / 0.279 / 0.336** | 8.01 / 8.48 / 8.77 | 13.67 / 14.51 / 15.03 | 21.7 |
| | off | 0.363 / 0.432 / 0.516 | 8.16 / 8.66 / 8.87 | 14.80 / 15.65 / 16.26 | 23.1 |
| HEVC 4K60, 500 Mbps | on | **0.413 / 0.490 / 0.578** | **18.12 / 18.93 / 19.37** | **27.98 / 29.02 / 29.47** | 32.9 |
| | off | 0.955 / 1.124 / 1.257 | 18.77 / 19.45 / 19.86 | 28.64 / 29.50 / 29.91 | 30.5 |
| AV1 4K60, 500 Mbps | on | **0.458** / 4.613 / 5.354 | 18.52 / 26.92 / 27.94 | 33.10 / 41.07 / 42.21 | 35.0 |
| | off | 1.036 / 4.792 / 5.552 | 18.32 / 26.98 / 28.16 | 32.96 / 40.81 / 42.00 | 33.8 |

**Kept on.** The first packet leaves 0.04 ms sooner on PyroWave at 1080p, 0.13 ms at 4K and about 0.55 ms on HEVC and AV1 at 4K, and HEVC's end to end falls 0.5 ms at p50 and p95. The whole send doesn't get shorter: the pace sets it. AV1's p95 is bimodal in both arms (its encode at this size runs 8.6 ms mean, 13.6 ms p95). A frame of one FEC block gains nothing: a first HEVC 4K round on the plain strip, P-frames of 27 to 41 KB, read 0.18 ms either way. CPU was 1 to 2.4 % of a core higher on three fixtures and 1.4 lower on PyroWave 4K, inside the run-to-run spread of up to 3 %. Recovery keyframes (`--recovery 16`, HEVC 1440p120 at 80 Mbps) left 0.03 ms sooner (0.365 against 0.401 ms), and every request was answered and decoded in both arms; `bottleneck.py --idr-probe 3:100` got 4 of 4 keyframes with no stall in either arm.

**AMF output prediction and output thread (both off).** HEVC at 80 Mbps beside `gpu_load` (60 fps, about half the 3D engine). O = both off, P = `amd_output_prediction`, T = `amd_output_thread`. 1080p240 six runs (OPTTPO), 1440p120 twelve runs in two orders (OPTTPO, then TPOOPT). The loaded host repeats pictures in every arm, so this compares arms, not absolute quality.

| Fixture, metric | O | P | T |
| --- | --- | --- | --- |
| 1080p240, end to end | 7.60 / 12.26 / 16.79 | 7.74 / 12.56 / 16.76 | 7.76 / **10.81 / 14.13** |
| 1080p240, encode (mean / p95 / p99) | 2.53 / 3.21 / 3.69 | 2.54 / 3.29 / 3.65 | 2.42 / **2.72 / 3.06** |
| 1080p240, picture age (mean / p95 / p99) | 19.5 / 30.5 / 38.0 | 19.5 / 28.6 / 34.3 | **17.3 / 24.1 / 29.0** |
| 1080p240, long intervals per run | 378 | 555 | 215 |
| 1080p240, host CPU | 21.5 | 20.9 | 24.1 |
| 1440p120, end to end p50, each order | **10.01, 9.88** | 10.86, 10.75 | 11.69, 10.72 |
| 1440p120, end to end p95 | 15.02, 15.01 | 15.26, 14.14 | 13.80, 14.88 |
| 1440p120, picture age p99 | 26.7, 26.4 | 27.0, 25.1 | 24.1, 23.8 |
| 1440p120, long intervals per run | 6, 3 | 7.5, 14 | 0, 0 |
| 1440p120, host CPU | 17.4, 15.8 | 16.7, 15.8 | 21.4, 17.5 |

Prediction shows no consistent gain: claim p95 and long intervals were worse in 3 of 4 comparisons and the median end to end later at 1440p120. The thread shortens the tails (encode p95 0.2 to 0.5 ms, picture age p99 2.5 to 9 ms, no long intervals at 1440p120), but the median end to end is 0.8 to 1.7 ms later at 1440p120 in both orders and it costs 1.7 to 4 % of a core. With a metric worse, both stay options, default off. The thread's host processing figure (about 0.03 ms) isn't comparable: it collects output off the stream thread.

**Fixed-rate pacing without a blocking output query near its tick** (`frame_pacing = grid`, A against B, HEVC 1440p120 at 80 Mbps, ABBA):

| Metric | 3.9.0 | B |
| --- | --- | --- |
| Claim (mean / p95 / p99) | 2.05 / 3.83 / 4.23 | 2.20 / 3.65 / **3.78** |
| Present to sent (mean / p95 / p99) | 5.85 / 7.31 / 7.80 | **5.65 / 7.07 / 7.41** |
| End to end | 13.17 / 15.53 / 16.47 | **12.98 / 15.16 / 15.71** |
| Picture age (mean / p95 / p99) | 18.3 / 20.4 / 21.0 | **17.7 / 19.1 / 19.5** |

Better tails at a claim mean 0.15 ms later. CPU read 13.9 and 16.8 % in this pair; the rounds below show no such cost.

**The whole build against 3.9.0, no settings.** HEVC 1440p120 at 80 Mbps, 8 runs (ABBA, BAAB); AV1 4K60 at 100 Mbps, 16 runs in three rounds; PyroWave 4K60 at 600 Mbps, 4 runs. All 28 passed every check, and no regression showed. PyroWave 4K, with pooled frame buffers: host CPU 27.4 to 24.0 % of a core, packetize stage 0.32 to 0.09 ms mean, first packet 0.496 to 0.229 ms median. AV1 4K's p99 looked worse for B in the first two rounds (picture age 1.7 to 2.1 ms higher) and reversed in the 8-run third (23.6 against 24.3); the per-run p99 picture ages overlap completely, 20.8 to 28.3 ms on 3.9.0 and 19.0 to 27.6 on B. HEVC 1440 p95 moved by ±0.4 ms with the order, and the other CPU differences ran both ways, -0.6 to +1.3 % of a core.

**GFNI parity (`fec_gfni`, on).** `butterpollo-video-packet-performance`, packetize with 20 % FEC, 3.9.0 (AVX2 parity) against B, ABBA BAAB, 4 runs each, median of the per-run medians in µs. The first frame's bytes were identical in every case. The Ryzen 7 8845HS has GFNI; the 5800X3D, without it, is the control.

| Shards | Encrypted | Reusable | 8845HS A | 8845HS B | B/A | 5800X3D A | 5800X3D B | B/A |
| ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 192 | no | no | 174.7 | 167.5 | 0.958 | 154.3 | 153.7 | 0.996 |
| 192 | no | yes | 159.3 | 156.3 | 0.981 | 139.1 | 141.0 | 1.014 |
| 192 | yes | yes | 208.9 | 204.0 | 0.977 | 183.2 | 181.4 | 0.990 |
| 576 | no | no | 534.8 | 513.7 | 0.961 | 471.2 | 468.5 | 0.994 |
| 576 | no | yes | 485.9 | 465.5 | 0.958 | 419.6 | 415.6 | 0.990 |
| 576 | yes | no | 680.5 | 662.6 | 0.974 | 603.1 | 597.8 | 0.991 |
| 576 | yes | yes | 627.3 | 607.0 | 0.968 | 557.6 | 551.2 | 0.988 |

**Kept on.** 2 to 4 % faster on large frames on the 8845HS, beyond the control's 0.988 to 1.017; at 32 shards both machines sit within ±3 %, which is noise. The GFNI parity test ran on the 8845HS (no "skipped" line) and passed.

**Not measured.** `pacing_follow_client_link` stays off: it acts only on a wired route whose device reports `pyrowaveLinkMbps` above 1 Gb/s, the test receiver can't send that, loopback reports no link, and there is no 2.5 GbE client. No stream ran with `fec_gfni` on the laptop; the probe compares binaries, not the switch. Keyframe admission across a frame's parts wasn't measured on its own; no freeze or lost frame appeared in either arm. `nvenc_output_event`: no NVIDIA GPU here. The installed host held an app with no session all night, so the runs used a copy of the harness whose idle check accepts that, with nothing else changed.

Raw runs: `C:\src\butterpollo-release\unified\rlperf` (`runs\`, every table in `tables.md`).

## November 8: gamepad feedback, touch and input under load

N = rlperf-int (bbf29cb7e plus the probe commits), O = the build before (7df088a66), on the RX 7900 XT PC. `input_path_probe` and `pad_feedback_probe` drive the host's own `Injector` and read what it would forward, so a stop or a run-on is judged on what the host forwards, not on motors. Load is one spinner per CPU at normal or HIGHEST priority. Single machine, and N always ran first in each pair, so any drift favours one side.

**Rumble at 500 changes a second** (3000 writes over 6 s, then a stop), from `XInputSetState` to the report the host forwards, p50 / p99:

| Pad, load | N | O |
| --- | --- | --- |
| ViGEm, idle | **0.065 / 0.114 ms**, 3001 reports, stop in 0.10 ms | 6.6 / 454 ms, 779 reports, stop never |
| ViGEm, HIGHEST | **0.070 / 0.325 ms**, 2981 reports, stop in 0.08 ms | 15.2 / 465 ms, 756 reports, stop never |
| VHF, idle (8 N, 5 O runs) | 4.49–4.73 / 9.0–9.6 ms, 547 reports | 4.43–4.68 / 9.0–9.5 ms, 547 reports |
| VHF, HIGHEST (runs that kept working) | 4.80–5.65 / 10.2–23.2 ms | 4.57–5.79 / 10.1–15.6 ms |
| VHF, idle, `gamepad_feedback_fast_poll` | 1.52–1.64 ms p50 | |
| VHF, HIGHEST, `gamepad_feedback_fast_poll` | 2.43–2.57 ms p50 | |

ViGEm: the old build forwarded about a quarter of the changes and in that run never the stop, which leaves the motors running; N forwards each notification as it completes. O was measured once. VHF: the driver coalesces to about 547 reports per 6 s in both builds. Two changes within 8 ms and then a stop, 40 bursts: the stop arrives in 0.10 ms against 16.4 on ViGEm, and in 9.9 against 10.7 ms on VHF (6.3 with fast poll). No burst in any arm ended with the motors running, and no report came after a seen stop. A DualSense lightbar or trigger report and a rumble-only report in one poll were both forwarded, 20 of 20, in both builds.

Fast poll gains about 3 ms at p50, but the gamepad thread used about twice the CPU while rumble flowed (a mean of about 78 against 35 ms per 6 s run, about 0.7 % of one core; `GetThreadTimes` counts in 15.6 ms steps, but every run went the same way). It stays off. ViGEm wakes on its event, so fast poll changes nothing there.

**Touch pinch**, `WM_POINTER` frames in a probe window, 200 passes, one run per build, apply p50:

| Case | N | O |
| --- | --- | --- |
| Two fingers, one move each per pass, idle | **27.9 µs**, 0.97 frames a pass | 49.3 µs, 1.95 |
| Two fingers, two moves each per pass, idle | **33.6 µs**, 0.97 | 144.5 µs, 3.85 |
| Two fingers, one move each, HIGHEST | **33.1 µs**, 0.97 | 48.5 µs, 1.95 |
| Two fingers, two moves each, HIGHEST | **33.6 µs**, 0.97 | 122.6 µs, 3.90 |
| One finger, idle | 30.8 µs, 1.00 | 15.2 µs, 1.00 |
| One finger, HIGHEST | 28.3 µs, 1.00 | 28.3 µs, 1.00 |

A pinch is one injection per pass instead of 2 to 4, with the same final contact positions (window digest). One finger's output is identical in both builds (same digest, 200 frames for 200 passes); its idle p50 doubled in this single run and matched under load. Not repeated, so no "unchanged" claim for it.

**Keyboard and mouse.** A mouse move behind a controller state (VHF, 3 pairs), whole pass p50: equal under normal and HIGHEST load (35 to 42 µs), but at idle N read 43.1 to 47.4 µs against 39.0 to 41.0, 4 to 8 µs slower in 3 of 3 pairs. The `SendInput` half, whose code didn't change, was also 2 to 7 µs higher in N, so part of it is likely drift from the fixed order; the cause isn't established. The 2 ms p99 under load is the 1 ms timer, in both builds. The receiver thread beside TIME_CRITICAL spinners stayed at 15 µs p50 with input priority against 10.5 ms without (O 22 µs; one run each). Over a loopback stream (nightjar-cli moving the mouse at 250 Hz, N only) the new `input_receive_to_injected_ms` read 0.14 to 0.15 ms p50 with p99 up to 0.39 ms idle and 0.47 ms under HIGHEST, about one pass per move. A USB/IP DualSense state reached its HID report in 63.5 against 67.6 µs p50 at idle, one run each, within noise. `absolute_left_release_delay`: at 0 the left release follows in 0.1 to 0.2 ms, at 10 in 10.3 ms, with the long-press right-click working; the default stays 10.

**Known issue, also in the old build.** Under HIGHEST load the VHF pad's rumble can stop being forwarded until the pad is reconnected, while writes still succeed: 3 of 11 N runs, 1 of 7 O. The same load holds 81 of 1500 VHF controller states past 500 ms in both builds, as WUDFHost at normal priority is starved. One N run's stop came after 298 ms (fast poll) and one not within 500 ms; that fits the same starvation, but 7 O runs are too few to rule out a regression.

**Not measured.** `gamepad_driver_host_priority`: raising WUDFHost needs SYSTEM, which this run didn't have, so its arms were off against off; it stays off. Browser (WebRTC) input, a client-drawn cursor through a display change, an O loopback stream, and repeats of touch, the receiver thread and USB/IP.

Raw runs: `C:\src\butterpollo-release\unified\rlperf-input` (probe `rust/windows/examples/pad_feedback_probe.rs`).

## November 6: Nightjar desktop at the display's own rate

AV1 at 1080p120 took 13 ms longer from arrival to the display than HEVC at 1080p60 on the 780M laptop. AV1 has nothing to do with it: the stream's rate does, against the display's. Kept: on Windows at V-Sync with Lowest latency or Balanced, a stream with no refreshes to spare skips a picture instead of queueing behind the last one, and its phase lock aims for the desktop's deadline instead of the refresh. Windows only: Linux's V-Sync path is unchanged and unmeasured, and Android has no such path.

Release builds of Nightjar desktop on a Ryzen 7 8845HS laptop with a 780M, windowed at 960x540 in a corner of its 120 Hz panel unless "borderless", 1080p at 50 Mbps at 120 fps and 30 Mbps at 60 fps, motion probe with noise, 45 s per run with the first 5 s discarded. Times in ms. Arrival to display (r2f) runs from a frame's first packet to its flip, from the swap chain's statistics, not a camera. Call is the present call. Repeats are refreshes that showed a picture again.

**Where it goes.** Loopback against a 3.7.0 test host, before the fix, single runs:

| Stream | r2f p50 / p95 / p99 | Decode p50 | Call p50 |
| --- | --- | ---: | ---: |
| AV1 120 | 22.43 / 24.45 / 25.07 | 5.29 | 8.07 |
| HEVC 120 | 22.85 / 24.43 / 26.18 | 6.42 | 8.12 |
| HEVC 120, 30 Mbps | 23.34 / 24.46 / 25.01 | 6.89 | 8.12 |
| AV1 120, 20 Mbps | 16.16 / 24.28 / 25.10 | 0.23 | 7.80 |
| AV1 120, 10 Mbps | 16.07 / 24.15 / 24.83 | 0.20 | 7.74 |
| AV1 120, no noise | 22.52 / 24.62 / 25.20 | 4.92 | 8.09 |
| AV1 90 | 6.39 / 10.64 / 12.72 | 0.15 | 0.32 |
| AV1 60 | 9.61 / 11.01 / 12.13 | 0.17 | 0.33 |
| HEVC 60 | 9.42 / 10.98 / 16.25 | 0.20 | 0.34 |
| HEVC 60, 50 Mbps | 9.57 / 11.87 / 18.49 | 0.21 | 0.35 |

HEVC at 120 fps reads like AV1, the p95 stays at 24 at every bitrate, and the call stays at 8 ms. Under 30 Mbps the decoder's work no longer collides with the wait, so the p50 falls to 16, and that's all a lower bitrate changes. With a stream rate equal to the panel's there is no refresh to spare, so once a picture misses one, each present waits behind the last for good: 8 ms a call. That wait holds the D3D11 lock, so FFmpeg's D3D11VA submit waits for it as well, and that wait reads as decode time. With V-Sync off, the same streams decode in 0.15 to 0.20 ms and call in 0.31.

What the present can do about it, AV1 120: `Present(0, 0)` 21.09 / 24.58 / 26.52 with call 8.05, a frame latency of 3 on top 38.25 / 41.24 / 42.75 with call 8.00, `Present(1, DXGI_PRESENT_DO_NOT_WAIT)` 6.81 / 7.91 / 8.26 with call 0.33. 120 fps on the panel at 60 Hz has the same queue: 51.59 / 88.87 / 121.93 and 51.52 / 153.41 / 188.10 with 531 and 504 pictures lost before, 18.52 / 20.84 / 26.14 and 18.47 / 20.68 / 26.14 with 133 and 107 after.

**Against a real host.** Loopback can't show the phase lock, because the source sets the rate there. A 3.8.0 host on the RX 7900 XT PC, capturing the probe's window on a 240 Hz monitor, client on the laptop over Wi-Fi, A = the old present, S = the final build, ABBA:

| Leg | Arm | fps | Decode p50 | Call p50 | r2f p50 / p95 / p99 / max | Repeats | Lost |
| --- | --- | ---: | ---: | ---: | --- | ---: | ---: |
| AV1 120 | A | 119.87 | 0.12 | 4.37 | 12.78 / 18.70 / 23.11 / 24.01 | 5 of 4793 | 0 |
| AV1 120 | S | 119.48 | 0.11 | 1.81 | 9.57 / 13.14 / 13.78 / 14.40 | 21 of 4759 | 16 |
| AV1 120 | S | 119.26 | 0.11 | 2.92 | 11.26 / 12.68 / 13.23 / 20.13 | 31 of 4742 | 15 |
| AV1 120 | A | 120.01 | 0.11 | 5.95 | 14.40 / 15.50 / 15.83 / 16.48 | 0 of 4770 | 0 |
| HEVC 120 | A | 119.89 | 0.13 | 4.71 | 15.96 / 17.22 / 17.57 / 18.51 | 4 of 4782 | 0 |
| HEVC 120 | S | 119.75 | 0.14 | 2.06 | 10.24 / 11.54 / 11.98 / 14.71 | 10 of 4775 | 8 |
| HEVC 120 | S | 119.69 | 0.13 | 2.79 | 12.62 / 13.92 / 14.32 / 14.79 | 12 of 4773 | 8 |
| HEVC 120 | A | 119.91 | 0.14 | 4.81 | 15.36 / 18.91 / 19.80 / 24.18 | 4 of 4783 | 0 |
| HEVC 60 on 60 Hz | A | 60.02 | 8.61 | 16.38 | 41.87 / 49.76 / 52.59 / 55.38 | 2 of 2397 | 36 |
| HEVC 60 on 60 Hz | S | 59.94 | 0.21 | 0.33 | 11.29 / 14.32 / 15.37 / 22.49 | 4 of 2397 | 4 |
| HEVC 60 on 60 Hz | S | 60.00 | 0.25 | 0.38 | 11.65 / 14.45 / 15.39 / 20.60 | 1 of 2400 | 1 |
| HEVC 60 on 60 Hz | A | 60.01 | 8.86 | 16.43 | 42.47 / 50.08 / 53.01 / 54.67 | 0 of 2399 | 34 |
| AV1 120 borderless | A | 119.86 | 0.12 | 5.71 | 17.16 / 21.18 / 22.37 / 23.01 | 6 of 4792 | 0 |
| AV1 120 borderless | S | 119.69 | 0.11 | 2.80 | 12.26 / 15.60 / 15.96 / 20.53 | 12 of 4773 | 9 |
| AV1 120 borderless | S | 119.84 | 0.12 | 1.85 | 9.82 / 11.03 / 11.36 / 18.15 | 7 of 4777 | 7 |
| AV1 120 borderless | A | 119.83 | 0.13 | 4.17 | 12.66 / 16.48 / 19.86 / 21.85 | 7 of 4777 | 0 |

At 60 Hz arrival to display improves by 30 ms at p50 and lost pictures fall from about 35 to 1 and 4, with repeats within noise, 4 and 1 against 2 and 0 (one earlier A run sat a refresh lower, at 20.73, and S still leads it by 9). At 120 Hz arrival to display falls by 3 to 4 ms at p50 and 4 to 6 at p95, pooled per leg. The price is there: repeats go from 0 to 0.15% to 0.15 to 0.65%, and 7 to 16 of about 4770 pictures are lost where none were. Each repeat is one refresh, 8 ms, at worst one more every 1.3 s than before. Pictures the host moves a picture later, 4.2 ms from a 240 Hz source, sit anywhere in that range, which is why S spreads from 9.6 to 12.6 between runs. Client CPU reads the same in both arms, 1.9 to 3.0% of the machine.

**Why the phase lock had to change.** It held the stream's early edge 1.5 ms before the refresh. A composed window's picture has to be ready well before that: with the present at 4 ms past a refresh at 120 Hz, 22 of 30 missed and at 3 ms none of 90, so 4.5 ms before the refresh. At 60 Hz it is softer, none of 1338 up to 9 ms past the refresh, 12 to 27% at 12 ms, 27 to 79% at 13 ms, so about 5 ms. So the lock's own margin put pictures past the deadline. The client now reports its slack to the deadline instead, 3 ms plus a quarter of a refresh before the refresh and at most 3/5 of a refresh: no host change, and a Rubylight host of any version follows it. At 60 Hz a target of 5 ms repeated 61 to 69 of 2340 and 7 ms 1 to 5. A later target is no better, 8.5 ms at 60 Hz repeated 91 and took 19 ms. At 120 Hz 5.5 ms lost 223. The time a refused present tries again went from 3 ms to 5 ms because of the same lock: 3 ms repeated 0, 12 and 88 of about 4750, 5 ms 10, 16, 21 and 31.

**Without a phase lock.** Loopback stands in for a source the lock can't steer. S = final build, A from the build before, whose old path is the same code:

| Leg | Arm | fps | Decode p50 | Call p50 | r2f p50 / p95 / p99 / max | Repeats | Lost |
| --- | --- | ---: | ---: | ---: | --- | ---: | ---: |
| AV1 120 | A | 120.01 | 4.46 | 8.06 | 21.10 / 24.44 / 25.02 / 29.46 | 0 of 4798 | 37 |
| AV1 120 | A | 119.99 | 4.88 | 8.09 | 22.44 / 24.53 / 25.84 / 31.78 | 1 of 4797 | 42 |
| AV1 120 | S | 119.91 | 0.17 | 0.36 | 6.76 / 11.71 / 13.84 / 14.92 | 4 of 4795 | 19 |
| AV1 120 | S | 119.92 | 0.17 | 0.35 | 6.70 / 11.13 / 13.44 / 14.69 | 4 of 4795 | 23 |
| HEVC 120 | A | 120.02 | 6.52 | 8.13 | 22.95 / 24.34 / 25.28 / 29.51 | 0 of 4798 | 41 |
| HEVC 120 | A | 120.02 | 6.78 | 8.12 | 23.21 / 24.39 / 25.41 / 32.00 | 0 of 4798 | 35 |
| HEVC 120 | S | 119.99 | 0.19 | 0.34 | 6.59 / 7.95 / 12.95 / 14.83 | 1 of 4797 | 18 |
| HEVC 60 on 60 Hz | A | 60.01 | 2.08 | 16.48 | 35.03 / 47.09 / 51.27 / 55.03 | 0 of 2399 | 17 |
| HEVC 60 on 60 Hz | A | 60.02 | 2.14 | 16.48 | 35.00 / 42.02 / 50.73 / 55.14 | 0 of 2399 | 15 |
| HEVC 60 on 60 Hz | S | 60.03 | 0.22 | 0.35 | 10.08 / 18.30 / 19.26 / 23.16 | 0 of 2400 | 1 |
| HEVC 60 on 60 Hz | S | 59.92 | 0.20 | 1.40 | 18.08 / 19.17 / 21.19 / 27.21 | 4 of 2393 | 30 |

With a hold of 3 ms the AV1 120 p95 read 7.95 and p99 8.57 and 11.28, with 9 and 6 repeats: the longer hold costs up to 4 ms at p95 and 5.3 at p99 there, and saves repeats. It stays well under the old path, and the phase-locked stream is what it is for.

**Where it stops, and the rest.** A borderless window with the host on the same iGPU, which is composed like a window, had 1.1 to 2.4% repeats. That is what the guard is for: each picture waits its turn again where 15 of 1024 miss twice in a row, after the first 1024. Tripped, in an earlier build with a hold of 3 ms, it still beat the old path there: r2f 15.66 / 16.73 / 17.04 and 15.69 / 16.66 / 16.93 with no repeats against 15.72 / 16.82 / 24.29 with none. A first version with one window tripped on every run, and most misses fall in a stream's first seconds. Controls on the same build, gated off, so the old path: HEVC 60 on 120 Hz r2f p50 9.40 against earlier runs' 9.2 to 9.9, AV1 90 on 120 Hz 6.54 against 6.32 to 6.40, single runs. A bursty source (2, 30, 2, 30, 50 ms) 6.80 / 8.43 / 13.75 with 22 lost, against 15.82 / 24.20 / 24.90 and 15.57 / 24.01 / 24.80 with 25 and 12. A GPU overloaded by another program, at about 16 fps either way: 175.45 / 183.34 / 225.67 with 574 lost, against 289.08 / 303.86 / 351.72 and 288.82 / 314.10 / 351.16 with 521 and 462.

**November 7: where the 120 Hz repeats come from.** Per-second timelines of the S runs and the host's phase lock log put almost every repeat in one kind of episode: the source's frames arrive a picture (4.2 ms) earlier for 1 to 2 s and come back by themselves, the host answers that report, or a drift it spoiled, with a hop later, and that lands the frames at the deadline (arrival to flip 5 to 7 ms) with repeats and lost pictures in clusters until the next hop. The aim wasn't the cause, so the deadline and the hold stayed as they were. Kept: a stream that skips sends the host its last accepted place while a report moved more than a fifth of a refresh or spread past a quarter; a new place goes through after 2 s, at once after a missed refresh, and unheld while a lock finds its place. Same setup, AV1 120 windowed, N = this build, O = the build before:

| Arm | r2f p50 | True repeats | Lost |
| --- | ---: | ---: | ---: |
| N | 11.24 / 9.63 / 10.88 | 18 / 31 / 25 of about 4700 (0.38 / 0.65 / 0.53%) | 11 / 15 / 8 |
| O | 9.09 / 11.51 / 9.96 | 68 / 31 / 45 (1.43 / 0.66 / 0.95%) | 61 / 17 / 34 |
| A, the old present | 11.12 | 11 (0.23%) | 0 |

About half the repeats and lost pictures, latency within noise, and still above the old present's repeats: the trade stays, at a smaller price. A second fix, skipping a picture when two or more stood in front of the display for 64 presents, changed nothing and made a 60 Hz run worse, so it was dropped. HEVC and borderless couldn't be measured again, see below.

**Exclusive fullscreen**, AV1 120, same host: A 13.72 / 18.67 and 13.62 / 18.09 (p50 / p95) with 7 and 5 repeats (0.15, 0.11%); N 11.82, 10.71, 10.88, 11.27, 9.30 at p50 and 13.7 to 16.6 at p95 with 19 to 28 repeats (0.41 to 0.61%); O 11.76 and 11.75 with 17 and 29. The skipping present gains 2 to 4 ms there as well at the same repeat price, and the held reports make no difference, since nothing composes it.

**A refresh behind.** The 60 Hz run that stayed a refresh behind (33.40) is the laptop, not the client. After the fullscreen runs on November 7 the laptop's compositor went into a state where every windowed present sat two refreshes deeper, the old present's too: depth 3 to 4 at 120 Hz and arrival to display about 26 ms in every arm (A, O, N, with 641 to 969 counted repeats), depth 2 at 60 Hz with 27.63 ms. Switching the panel to 60 Hz and back didn't clear it, and exclusive fullscreen was unaffected (10.88). Earlier fullscreen runs didn't set it off, so the trigger stays unknown.

Getting out of it without a reboot, one windowed AV1 120 run after each step, old build, r2f p50: before 27.49; a new client window and swap chain clears nothing (every run starts both, and fullscreen runs entered and left exclusive mode in between); the panel at 2560x1600 for 3 s and back 27.46; the 780M restarted (`pnputil /restart-device`) 26.11; DWM ended and restarted by Windows 26.26. Nothing short of a reboot cleared it, so Nightjar can't get itself out and got no recovery. What sets it apart: true repeats stay normal at 0.2 to 0.65%, while the swap chain's statistics skip a count about 1000 times in 40 s against none before. The 120 Hz counts above overcount for that reason. Ruled out: the host and source (240 fps captured, 120 sent, the same in both states), power (on AC with the best-performance overlay, no power event near the start), the Rubylight virtual display (no monitor on it all day), other windows presenting. The 780M reports no overlay planes (MPO) and hardware scheduling off in this state; whether it had them before is unknown. Without a camera it stays open how much of the extra 16 ms is a real wait and how much is late statistics.

**240 Hz client.** The PC (RX 7900 XT, 240 Hz monitor) over loopback, 1080p240, true repeats (refreshes passed less pictures flipped; the repeat count above overcounts when the statistics skip a count, as they do at 240 Hz): AV1 r2f p50 A 9.09 / 12.36 / 8.98, O 8.99 / 8.91, N 9.42 / 12.49, repeats A 0.19 / 0.19 / 0.06%, O 0.34 / 0.37%, N 0.58 / 0.46%. HEVC A 12.02 / 11.94 (p95 16.37 / 12.90, repeats 0.43 / 0.96%), O 11.91 / 11.53 (p95 12.87 / 12.74, 0.18 / 1.50%). No gain at p50 at 240 Hz, better HEVC tails and a slight AV1 repeat cost; no gate added. Loopback only, so no phase lock.

**Not measured:** a wired laptop (it has only Wi-Fi), NVIDIA or Intel clients (none here), 240 Hz over a network, a source that isn't a 240 Hz window, Linux. FPS limit and Smoothest video keep their queue.

Raw runs: `C:\src\butterpollo-release\unified\nj780m`: `runs10`, `runs12`, `runs13` loopback, `runs14` real host and final (`-j1`, `-j2`), `pc-j\pc-host.log` the host's phase lock reports, `runs15` November 7 (`-k`, `-q`, `-t`, `-u`), `pc-p240`, `pc-p240b` the 240 Hz client.

## November 6: Android video decryption with the phone's AES instructions

Nightjar's Rust engine decrypted video in software on Android: RustCrypto's `aes` and `polyval` crates only compile their ARMv8 backends with `--cfg aes_armv8 --cfg polyval_armv8`, and the app was built without them. With the flags they detect the CPU at run time, and a `compile_error!` now keeps the Android build from losing them. It only matters where video is encrypted: the host's defaults encrypt it over the internet and not on a LAN.

Bench on a Retroid Pocket 6, decrypting video packets: 162 to 634 MB/s, 8.6 to 2.2 µs per packet, 6.2 % to 1.6 % of a core at 80 Mbps.

Live on the same device, a 3.7.0 host on the 780M laptop with `lan_encryption_mode = 2` and full-screen noise, AV1 1080p120 over Wi-Fi, 40 s per arm in ABBA order, thread CPU over the steady part of each arm. A = main, B = with the flags. CPU in % of one core.

| Encoded | Arm | Sent Mbps | Receive thread | Whole app |
| --- | --- | ---: | --- | --- |
| 40 Mbps | A | 57.2, 57.3 | 8.5, 8.3 | 44.4, 42.8 |
| 40 Mbps | B | 57.5, 57.6 | 5.4, 5.6 | 41.0, 41.0 |
| 60 Mbps | A | 87.0, 87.0 | 13.2, 11.5 | 45.0, 46.9 |
| 60 Mbps | B | 74.6, 87.5 | 11.5, 6.3 | 43.1, 41.4 |

**Kept.** The receive thread's 2.9 points at 57 Mbps sent match the bench's prediction of 3.3. The 74.6 Mbps B run is not a steady comparison: link adaptation cut it from 47 to 40 Mbps halfway. The thread is identified by its share of the work, not by name (the JVM attach renames it). Without encryption the same arms read the same within noise, as they should. Raw runs: `C:\src\butterpollo-release\unified\aes-android\aes3`.

## November 6: Nightjar desktop's video scheduling on Windows (left as it was)

Two changes from the `nj-sched` branch: raised stream threads on Windows (P) and video submitted from the receive thread with D3D11VA (direct). Neither landed. Release builds in loopback against a 3.7.0 test host: Nightjar desktop in a 960x540 corner window over the motion probe with noise, Vsync pacing, 45 s per run with the first 5 s discarded, two runs per arm in ABBA order, pooled. HEVC 1080p60 at 30 Mbps, AV1 1080p120 at 50 Mbps, and the HEVC leg again with one spinning Python process per logical CPU. Times in ms from the client's timing CSV; queue wait is the wait before the decoder, receive to present runs from the frame's arrival to its present.

Ryzen 7 8845HS laptop with a 780M, A = main, D = direct alone:

| Leg | Arm | Queue wait p50 / p95 / p99 | Decode p50 / p95 / p99 | Receive to present p50 / p95 / p99 / p99.9 / max | Lost | Replaced |
| --- | --- | --- | --- | --- | ---: | ---: |
| AV1 120 | A | 0.020 / 0.105 / 1.292 | 4.814 / 7.927 / 8.833 | 14.286 / 16.765 / 18.339 / 21.520 / 26.51 | 99 | 154 |
| AV1 120 | D | 0.009 / 0.031 / 0.038 | 6.390 / 8.265 / 9.550 | 14.856 / 16.653 / 18.114 / 23.720 / 26.17 | 74 | 176 |
| HEVC 60 | A | 0.024 / 0.048 / 0.062 | 0.212 / 0.369 / 0.426 | 0.939 / 2.487 / 4.269 / 7.329 / 9.73 | 0 | 41 |
| HEVC 60 | D | 0.010 / 0.026 / 0.038 | 0.209 / 0.360 / 0.417 | 0.894 / 2.726 / 5.935 / 8.164 / 9.12 | 0 | 39 |
| HEVC 60 busy | A | 0.021 / 0.046 / 0.061 | 0.199 / 0.320 / 0.400 | 0.807 / 2.415 / 4.235 / 5.538 / 7.21 | 0 | 23 |
| HEVC 60 busy | D | 0.012 / 0.029 / 0.045 | 0.201 / 0.322 / 0.397 | 0.795 / 2.362 / 4.001 / 6.408 / 9.21 | 0 | 25 |

RX 7900 XT PC, A = main, B = direct plus P, P = raised threads alone:

| Set | Leg | Arm | Queue wait p50 / p95 / p99 | Decode p50 / p95 / p99 | Receive to present p50 / p95 / p99 / p99.9 / max | Lost | Replaced |
| --- | --- | --- | --- | --- | --- | ---: | ---: |
| 1 | AV1 120 | A | 0.014 / 0.018 / 0.028 | 0.133 / 0.173 / 0.205 | 0.446 / 0.518 / 0.558 / 0.632 / 0.96 | 0 | 11 |
| 1 | AV1 120 | B | 0.003 / 0.004 / 0.005 | 0.132 / 0.175 / 0.209 | 0.434 / 0.511 / 0.572 / 0.729 / 1.72 | 0 | 12 |
| 1 | HEVC 60 | A | 0.014 / 0.017 / 0.027 | 0.167 / 0.203 / 0.233 | 0.508 / 0.586 / 0.677 / 0.915 / 1.06 | 0 | 3 |
| 1 | HEVC 60 | B | 0.004 / 0.005 / 0.007 | 0.162 / 0.203 / 0.241 | 0.520 / 0.605 / 0.654 / 0.801 / 0.91 | 0 | 4 |
| 1 | HEVC 60 busy | A | 0.012 / 0.013 / 0.015 | 0.172 / 0.191 / 0.216 | 0.546 / 0.608 / 0.666 / 1.487 / 2.92 | 1 | 5 |
| 1 | HEVC 60 busy | B | 0.004 / 0.005 / 0.005 | 0.168 / 0.187 / 0.199 | 0.534 / 0.580 / 0.617 / 0.729 / 1.55 | 0 | 4 |
| 2 | AV1 120 | A | 0.014 / 0.023 / 0.029 | 0.135 / 0.178 / 0.219 | 0.453 / 0.525 / 0.574 / 0.658 / 0.72 | 0 | 11 |
| 2 | AV1 120 | P | 0.014 / 0.023 / 0.030 | 0.134 / 0.177 / 0.209 | 0.455 / 0.522 / 0.566 / 0.672 / 0.81 | 0 | 12 |
| 2 | HEVC 60 | A | 0.014 / 0.018 / 0.028 | 0.161 / 0.189 / 0.215 | 0.505 / 0.571 / 0.612 / 0.667 / 0.73 | 0 | 4 |
| 2 | HEVC 60 | P | 0.014 / 0.019 / 0.028 | 0.164 / 0.205 / 0.232 | 0.523 / 0.601 / 0.668 / 0.807 / 1.44 | 0 | 4 |
| 2 | HEVC 60 busy | A | 0.013 / 0.015 / 0.017 | 0.190 / 0.224 / 0.300 | 0.585 / 0.669 / 0.729 / 1.169 / 1.70 | 0 | 6 |
| 2 | HEVC 60 busy | P | 0.013 / 0.015 / 0.017 | 0.185 / 0.210 / 0.295 | 0.577 / 0.656 / 0.723 / 0.791 / 1.57 | 0 | 6 |
| 3 | HEVC 60 | A | 0.014 / 0.017 / 0.027 | 0.160 / 0.182 / 0.207 | 0.497 / 0.561 / 0.618 / 0.744 / 0.85 | 0 | 4 |
| 3 | HEVC 60 | P | 0.014 / 0.019 / 0.028 | 0.162 / 0.192 / 0.220 | 0.510 / 0.579 / 0.615 / 0.677 / 0.88 | 0 | 4 |

**Raised threads: dropped.** Under full CPU load receive to present improved by 0.008 at p50 and 0.013 at p95, and AV1 did not change, but idle HEVC read worse in both sets (p50 +0.018 and +0.013, p95 +0.030 and +0.018, decode p95 +0.016 and +0.010). Windows threads stay at normal priority.

**Direct submit: dropped.** Queue wait fell in every leg on both machines, and AV1's queue p99 on the laptop fell from 1.29 to 0.04. What the viewer gets is receive to present, and that got worse where it counts: AV1 on the laptop +0.57 at p50 in both runs (14.24 and 14.33 against 14.87 and 14.84) with decode p50 +1.58, and idle HEVC +0.24 at p95 and +1.67 at p99, also in both runs (p99 3.63 and 4.87 against 6.07 and 5.63). Only the busy leg improved through p99, and its p99.9 read worse. The baseline's queue wait was also far shorter than the branch assumed: 14 to 24 µs a frame at p50 is all there was to win. Raw runs: `C:\src\butterpollo-release\unified\njsched` for the PC (`results-batch1.jsonl`, `results-batch2-priority.jsonl`, `results-batch3-priority-hevc.jsonl`), its `laptop` folder for the laptop.

## November 6: automatic pacing that stays under a rate that lost (left as it was)

On main the rate steps ×1.125 up past a link, halves on loss, then climbs back past the link, so it keeps causing its own loss. The `hw-pacing` branch tried to end that, and it did not land: a loss cut capped the climb at 3/4 of the rate that lost and a try above the cap waited 60 s, doubling up to 300 s, in steps of 5 to 40%. A lone failed probe kept the old hold and set no cap; a substantial loss or a second failure near the same rate capped. Failed frames cut too: three keyframes in 15 s, or for ordinary frames three in one sample, or ten in the window at 1 in 90 or worse. Cuts within 5 s counted as one incident, and a new route cleared the cap. Nothing changed before the first loss. On a wired client only `host_adaptive_pacing = true` moves the pace (`automatic_pacing=true client_wireless=false`); without it the client gets a fixed 800 Mbps cap.

**Dropped: the final build does not earn its place.** No gain on a healthy link or a stray loss, a gain at 30 Mbit that costs 0.6 ms of send and receive to present, nothing at 40 Mbit, and worse at 150 Mbit. The earlier build below gained at 40 Mbit from the wired PC, at 1 to 3.4 ms more send; the final build has not been run on limited links from that PC. Against 3.7.0, aabb blocks, 60 s per run, 720p60 clip in a window, Nightjar desktop on the NUC with software decode, limits as `tc tbf` with a 16 kB queue on the NUC's incoming video only. Build is `675e9dbcf`, and `0e4d19738` for the 30 Mbit leg, both on the 3.7.0 commit `69570d87b` and kept as local ref `hwpacing-measured`. Not measured: Wi-Fi clients and PyroWave in A/B (one smoke each on the Retroid; a PyroWave stream logged no pacing changes), a real fast link, and limited links from the RX 7900 XT, which stopped being available mid-run. The limited and no-limit legs ran from the Radeon 780M laptop instead, which is on Wi-Fi: its ceiling follows the bitrate, so at a 40 Mbit limit the pace sits at 38 and never overshoots, which is why 30 Mbit was added. Raw runs: `C:\src\butterpollo-release\unified\hwpacing\lap-nuc` and `...\nuc`, analysis `hwpacing_an.py` beside them.

Laptop host, after the first 10 s, per-run means except where noted. Send, present-to-sent, arrival and receive-to-present are medians of the run values (range for the last two):

| Limit, target | Build | Runs | Unrecovered frames (per run) | Recovered frames | Missing packets | Keyframe requests | Link steps down | Mean pace, Mbps | Dropped at the limit, whole stream | Send ms | Present-to-sent ms | Arrival p50 ms | Receive to present ms |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| HEVC 30 Mbit, 25 Mbps | 3.7.0 | 4 | 3.0 (0, 0, 0, 12) | 30.8 | 119 | 3.0 | 0.2 | 34 | 241 | 13.61 | 22.01 | 4.01 (3.49-4.09) | 21.76 (19.64-22.14) |
| | final | 4 | 1.2 (0, 0, 0, 5) | 5.8 | 32 | 1.2 | 0.2 | 30 | 162 | 14.22 | 22.51 | 3.77 (3.56-3.93) | 22.34 (19.43-22.37) |
| HEVC 40 Mbit, 25 Mbps | 3.7.0 | 4 | 0.8 (0, 0, 2, 1) | 2.0 | 14 | 0.5 | 0 | 37 | 18 | 11.61 | 19.73 | 3.65 (3.45-4.11) | 19.31 (19.26-20.06) |
| | final | 4 | 11.0 (44, 0, 0, 0) | 2.8 | 120 | 3.8 | 0.5 | 34 | 284 | 11.52 | 19.52 | 3.66 (3.49-4.70) | 19.34 (19.26-21.76) |
| AV1 40 Mbit, 25 Mbps | 3.7.0 | 4 | 0 | 1.2 | 4 | 0 | 0 | 38 | 6 | 11.61 | 19.59 | 3.42 (3.10-3.55) | 25.20 (23.72-25.56) |
| | final | 4 | 0 | 0.2 | 1 | 0 | 0 | 38 | 4 | 11.42 | 19.30 | 3.35 (3.22-3.71) | 25.16 (24.11-26.01) |
| HEVC 150 Mbit, 100 Mbps | 3.7.0 | 4 | 6.2 (9, 9, 4, 3) | 84.2 | 232 | 6.2 | 0 | 120 | 376 | 4.22 | 12.37 | 3.03 (2.87-3.19) | 14.66 (14.63-15.44) |
| | final | 4 | 7.5 (4, 10, 10, 6) | 107.8 | 306 | 7.5 | 1.0 | 112 | 502 | 5.13 | 13.23 | 3.11 (2.91-3.41) | 15.26 (14.42-15.47) |
| No limit, 65 Mbps | 3.7.0 | 4 | 0 | 41.0 | 42 | 0 | 0 | 102 | n/a | 5.42 | 13.38 | 2.97 (2.87-3.10) | 15.55 (15.54-15.57) |
| | final | 4 | 0 | 31.0 | 31 | 0 | 0 | 102 | n/a | 5.42 | 13.42 | 3.08 (2.92-3.26) | 15.57 (15.53-15.86) |

At 30 Mbit the cap was set in three of four runs, and missing packets and recovered frames fell by about three quarters. Lost frames over the whole stream did not fall (5.8 to 6.2): the opening ramp still overshoots before any cap exists, and in the first 10 s the final build lost 5.0 frames per run against 2.8. At 40 Mbit the median run shows no loss in either build; one final-build run took a burst of 1131 drops at the limit, lost 44 frames and capped at 14 Mbps, and whether the cap prolonged that is not known. At 150 Mbit no run set a cap, yet the final build sent 0.9 ms slower, dropped more and stepped the bitrate down once per run after the first 10 s, against never. The 65 Mbps leg is not a fast link: the laptop's ceiling held the pace at 102.

Stray loss on a fast link, RX 7900 XT over wired Ethernet, HEVC 65 Mbps with no rate limit, loss on the NUC's incoming video only, 25 s into the stream, pace over the next 30 s:

| Loss | Runs per build | Packets dropped | Pace after, both builds | Cuts and caps, both builds | Present-to-sent ms, 3.7.0 / final | Arrival p50 ms, 3.7.0 / final |
|---|---|---|---|---|---|---|
| 1.5% for 200 ms | 4 | 4 to 15 | 800 Mbps throughout | 0 | 7.08 / 6.95 | 4.86 / 4.59 |
| 100% for 40 ms | 4 | 112 to 168 | 800 Mbps throughout | 0 | 7.14 / 7.16 | 4.73 / 4.76 |
| 100% for 80 ms | 2 | 223 to 278 | 800 Mbps throughout | 0 | 6.87 / 6.91 | 4.47 / 4.52 |

3.7.0 did not cut on these either, so here the false-alarm case has nothing to fix. The 80 ms leg stopped at two runs per build.

The AV1 receive-to-present rise of 4 ms did not return: 25.20 against 25.16, with the pace equal in both builds, so it remains unexplained. AV1 sits about 6 ms above HEVC in both builds, with decode at 7.9 ms against 5.4 ms on the NUC's software decoder.

**An earlier build.** Everything below is from `0d15aa194` on `hw-pacing`, before the false-alarm rules, and does not describe the final build.

**The limits are scaled down.** Release builds on the RX 7900 XT with AMF, before (e5d3872ed) and after (0d15aa194), Nightjar desktop on the NUC over wired Ethernet with software decode, a 720p60 test clip, 60 s per run. The limit is `tc tbf` on the NUC's incoming video from the test host, with a 16 kB queue. 4K on a real 300 Mbps link stays unmeasured, and so do PyroWave and Wi-Fi clients, where the controller also runs. A 60 s run ends before a retry above the cap, so retries are covered by unit tests only. Successive streams alternate between ramping high and low in either build, for a reason not found, so runs are in aabb blocks.

Whole stream, per-run means. Send and present-to-sent are mean/p95/p99 ms, host processing is `moonlight_host_ms` as logged:

| Limit, target | Build | Runs | Packets dropped at the limit | Unrecovered frames | Recovered frames | Missing packets | Keyframe requests | Link steps down | Video kbps | Send ms | Present-to-sent ms | Host processing ms |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| HEVC 40 Mbit, 25 Mbps | before | 6 | 439 | 6.7 | 22.5 | 150 | 7.0 | 0.7 | 18189 | 7.09/8.27/14.86 | 14.08/22.65/34.94 | 0.55/0.77/1.61 |
| | after | 6 | 158 | 4.5 | 10.0 | 93 | 5.0 | 0.5 | 18350 | 9.36/10.82/13.06 | 16.30/24.54/34.93 | 0.53/0.77/1.60 |
| AV1 40 Mbit, 25 Mbps | before | 4 | 454 | 13.2 | 17.5 | 216 | 13.5 | 2.0 | 16284 | 5.50/7.21/11.23 | 12.93/26.09/32.95 | 0.73/1.03/1.10 |
| | after | 4 | 184 | 4.0 | 11.2 | 86 | 4.8 | 1.0 | 18057 | 8.88/11.45/15.13 | 16.19/25.71/37.16 | 0.76/1.09/1.34 |
| HEVC 100 Mbit, 65 Mbps | before | 4 | 268 | 8.5 | 25.8 | 191 | 9.0 | 0.8 | 47910 | 5.22/6.48/7.29 | 12.43/27.77/30.45 | 0.55/0.79/1.61 |
| | after | 4 | 290 | 5.8 | 29.5 | 171 | 6.8 | 0.2 | 50036 | 6.39/7.33/8.27 | 13.41/24.62/31.26 | 0.55/0.79/1.60 |
| HEVC 150 Mbit, 100 Mbps | before | 4 | 856 | 70.8 | 23.5 | 729 | 42.8 | 0.8 | 66554 | 6.68/7.57/8.48 | 13.47/29.08/31.36 | 0.59/0.78/1.44 |
| | after | 4 | 475 | 11.5 | 56.2 | 361 | 12.5 | 0.8 | 65019 | 5.32/5.81/7.05 | 12.44/26.21/30.17 | 0.57/0.82/1.70 |
| No limit, 65 Mbps | before | 6 | 0 | 0.2 | 0.2 | 4.0 | 1.2 | 0 | 50988 | 0.02/0.03/6.19 | 7.32/17.95/28.48 | 0.63/1.11/1.75 |
| | after | 6 | 0 | 0.0 | 0.3 | 2.7 | 1.0 | 0 | 50988 | 0.02/0.03/6.12 | 7.33/19.78/28.59 | 0.59/0.82/1.79 |

After the first 10 s, where the opening ramp (the same in both builds) is over:

| Limit | Build | Unrecovered frames (per run) | Missing packets | Keyframe requests | Link steps down | Mean pace, Mbps |
|---|---|---|---|---|---|---|
| HEVC 40 Mbit | before | 4.5 (2, 4, 6, 5, 7, 3) | 105 | 4.3 | 0.3 | 56 |
| | after | 0.2 (0, 0, 0, 0, 0, 1) | 13 | 0.2 | 0 | 46 |
| AV1 40 Mbit | before | 7.0 (2, 11, 12, 3) | 102 | 7.0 | 1.0 | 72 |
| | after | 0 (0, 0, 0, 0) | 3 | 0 | 0 | 44 |
| HEVC 100 Mbit | before | 7.5 (7, 7, 7, 9) | 171 | 7.0 | 0.8 | 97 |
| | after | 4.5 (2, 7, 6, 3) | 128 | 4.5 | 0.2 | 89 |
| HEVC 150 Mbit | before | 49.5 (13, 178, 2, 5) | 405 | 31.5 | 0 | 98 |
| | after | 7.0 (10, 3, 6, 9) | 249 | 7.0 | 0 | 95 |

At no limit both builds show nothing after 10 s. The 150 Mbit gain rests on one run before the fix that sat at a 123 Mbps pace; without that run the two builds look the same there. Packets dropped at 100 Mbit did not fall.

The cost on a limited link: host send and present-to-sent rise 1 to 3.4 ms at 40 and 100 Mbit because the pace is lower. `stage_send_queue_ms` barely moved (mean 0.04 in both, p99 1.71 to 0.44, 0.06 to 0.05, 0.32 to 1.44). Arrival at the client did not follow, since the link set delivery anyway. Client arrival against the run's fastest frames, and the client's receive-to-present median, in ms:

| Limit | Arrival p50/p95, before | Arrival p50/p95, after | Receive to present, before | Receive to present, after |
|---|---|---|---|---|
| HEVC 40 Mbit | 3.31/13.37 | 3.46/13.72 | 17.33 | 18.22 |
| AV1 40 Mbit | 3.18/14.80 | 3.37/13.47 | 16.75 | 20.71 |
| HEVC 100 Mbit | 3.06/12.79 | 3.15/13.33 | 15.68 | 16.53 |
| No limit | 2.87/12.60 | 2.89/12.69 | 12.22 | 12.34 |

The AV1 receive-to-present rise of 4 ms is not explained. It may be the NUC's software decode with more bitrate held, which was not checked.

On a clean link all runs of both builds took 18 steps to 800 Mbps, in 9.06 to 13.62 s before (mean 10.6) and 10.58 to 14.60 s after (mean 12.2). The code before the first loss is the same, so this is read as run-to-run spread, on six runs each.

`simulate_policy`, five minutes with a keyframe every 4 s and after every failed frame, the cap alone against before, as lost frames/recovered frames/cuts: 70 Mbps 587/249/2 to 294/33/3, 100 Mbps 38/14/7 to 8/4/2, 150 Mbps 14/14/7 to 6/6/3, 300 Mbps 64/14/7 to 32/6/3, 1 Gbps identical (0 lost, 20 rises, 800 Mbps). On hardware the cap alone was not clearly better, which is why failed frames count too.

## November 3: browser guests share the owner's encode

Release build on the dev PC (`webrtc_bench_guest_fan_out`, `cargo test -p butterpollo --release -- --ignored`), the owner's frame from the encoder's hand-off to "ready to packetize":

| Codec | Guests | Owner median | Owner p99 | Encoder hand-off |
|---|---|---|---|---|
| H.264 | 0 | 7.1 µs | 64.2 µs | 0.7 µs |
| H.264 | 1 | 5.9 µs | 54.5 µs | 8.0 µs |
| H.264 | 4 | 6.8 µs | 11.5 µs | 7.2 µs |
| AV1 | 0 | 8.6 µs | 13.5 µs | 0.7 µs |
| AV1 | 1 | 8.8 µs | 12.7 µs | 8.9 µs |
| AV1 | 4 | 9.7 µs | 13.8 µs | 9.8 µs |

The owner's own frames stay within about 1 µs of no guests. With guests the encoder's hand-off adds the copy into the shared buffer (and AV1's delimiter strip), 7-10 µs, so it stays on the encoder's thread. The H.264 p99 at 0 and 1 guests is scheduling noise in a 2 s run.

## November 3: audio capture cadence from Steam Streaming Speakers

Desktop Nightjar crackled (nightjar#68) and every client buffered 5 to 10 ms more audio when the host captured Steam Streaming Speakers, its default stream sink. Capturing the Realtek speakers instead, the same audio reached the wire at p50 5.0 and p95 5.5 ms. Isolated release-build host (`4e2ce01b1`, with the arms as hidden switches) on the RX 7900 XT PC, desktop Nightjar on the NUC, a steady tone on Steam Streaming Speakers. Wire lateness is each packet's NIC-timestamped arrival on the NUC against start + n × 5 ms, minus its rolling 5 s minimum. Capture to send is the send minus the read that delivered it, p50. Double reads are WASAPI packets read within 1 ms of the one before. 90 s per leg, in the order below.

| Leg | Arm | Wire lateness p50 / p95 / p99 (ms) | Capture to send p50 (ms) | Double reads |
| --- | --- | --- | ---: | ---: |
| A1 | baseline | 9.7 / 14.9 / 15.3 | 0.11 | 94 |
| B1 | keep-alive at the minimum engine period | 10.1 / 15.0 / 15.5 | 0.12 | 270 |
| A2 | baseline | 5.1 / 10.2 / 15.6 | 0.11 | 1 |
| C1 | 20 ms capture buffer | 9.8 / 15.5 / 16.0 | 0.14 | 2430 |
| C2 | 20 ms capture buffer | 10.2 / 15.2 / 15.6 | 0.13 | 847 |
| A3 | baseline | 10.4 / 15.0 / 15.4 | 0.12 | 220 |
| A4 | baseline | 9.9 / 14.9 / 15.3 | 0.11 | 146 |
| D1 | 1 ms polling, no capture event | 10.9 / 15.6 / 16.2 | 0.14 | 426 |
| D2 | 1 ms polling, no capture event | 10.5 / 15.1 / 15.7 | 0.18 | 364 |
| A5 | baseline | 10.4 / 15.0 / 15.5 | 0.14 | 214 |

The endpoint delivers one 480-frame packet per 10 ms engine period. Its own timestamps are steady (gaps 10.05 to 10.09 ms, p99 about 10.8), but it sometimes hands over two packets at once, and those double reads track the wire lateness: A2, with one, had p50 5.1. The host reads and sends within 0.2 ms in every leg. The minimum-period keep-alive changed nothing: the driver reports 480 frames as its default, fundamental, minimum and maximum period. A 20 ms buffer gave more double reads, and polling sent about 1 ms later. No arm reached p50 ≤ 5 and p99 ≤ 7 ms, so none was kept. The cause is the endpoint's own delivery jitter, not the host. The client's burst cushion (nj-audio) absorbs it. `audio_cadence_trace = true` stays as a hidden support switch: it writes every captured and sent packet to `logs\audio-cadence-<unix seconds>.csv` at stream end, and costs nothing when off.

## November 1: fixed-rate pacing after review (final build)

Two reviews of the change in the next two sections found cases its A/B had not covered. The final build fixes them:

- **A frame noticed late.** With several game updates a period, an in-phase capture noticed more than about two radii (1 to 2 ms) after composition waited for the next update, which was noticed as late, and so on to the 1.25-period bound. In a model of the pacer, a 240 Hz game at 120 fps noticed 0.9 to 1.5 ms late fell to 88 to 105 claims a second (picture age p95 4.3 to 5.8 ms, against 1.4 to 2.0 on main), and at 60 fps with a 2.2 ms notice to 45.8. An in-phase capture is now claimed once allowed, and the bound a wait ran into is kept until the claim.
- **A stale phase.** A learned phase stayed valid for three stream periods, so after the game's frames moved one refresh, or missed several in a row, the shifted frames were held to the bound. That was the first quiet pair's worse picture age below. A phase now ages out after three of the source's own updates.
- **Waits that bought nothing.** A wait now runs only for an update predicted before its deadline. The 1 ms notice at the bound applies only above one update a period; at one, a 60 Hz game on a 120 Hz display that missed a refresh lost about 1 ms at p95. A wait ends where the picture interval's would, except within 1 s of a missed refresh, so a game's frame before a hitch, a pause or a fall to 60 Hz is no longer held for a frame that does not come (model: 14 to 17 ms old against 9.6 ms on main).
- **A frame just early of its phase.** Other windows' compositions pull the learned center late, and a jittery 120 Hz game's frame 1.2 to 1.8 ms early waited for itself to the bound (model: 3 to 4 gaps of 21.8 ms a run, frames 6.6 ms old against 0.58). It now waits only to the phase center and the measured notice (max age 2.4 ms, no gap over 19 ms). Widening the in-phase radius instead took other windows' updates just before game frames (p95 age 7.1 ms).

Model (the reviewer's main-against-branch harness: 79 cases plus 36 scenarios with other windows at 30, 90 and 144 fps on 240 and 360 Hz displays, uneven games and capped VRR games): the final build is equal to or better than main everywhere except two trade-offs. A game phase that moves later costs one 21 ms gap per move, and the end of a run of missed refreshes costs a gap and a skipped game frame: 59.0 to 59.9 claims a second against 60.0 to 60.1, with a maximum picture age of 0.6 to 9.5 ms against main's 12.7. A restart that fixed the miss runs brought back other windows' extras (607 irregular game frame steps against 125), so it was not kept. Beside another window, a 120 Hz game kept every other frame: 0 irregular steps against main's 466 to 1620 in every display, rate and notice case.

Hardware: release builds, A = main (`65b13190e`) and B = the branch before the last fix, which only shortens the wait of a frame just early of its phase, each in the 3.1.1 package. HEVC 1080p60 with the motion strip at 120 Hz, except the other-window leg (H.264, ffplay at 30 fps beside the strip) and the 120 fps leg (HEVC 1080p120, the strip at 240 Hz). 30 s per run, interleaved, serverinfo 0/0 before each, no exit 3, CPU load 10 to 19 % in every run.

| Leg | Round | Arm | fps | Host total p50 / p95 / p99 | Publish to claim p95 | End to end p50 / p95 / p99 | Picture age mean / p95 / p99 |
| --- | --- | --- | ---: | --- | ---: | --- | --- |
| Other window 30 fps | 1 | A | 60.10 | 3.16 / 5.82 / 9.62 | 2.31 | 8.38 / 10.99 / 14.60 | 13.5 / 17.3 / 20.2 |
| Other window 30 fps | 1 | B | 59.97 | 3.08 / 4.93 / 11.84 | 1.93 | 8.51 / 10.19 / 17.16 | 11.3 / 17.9 / 20.6 |
| Other window 30 fps | 2 | B | 60.02 | 3.30 / 3.65 / 4.07 | 0.07 | 8.64 / 9.84 / 10.26 | 10.7 / 12.2 / 13.0 |
| Other window 30 fps | 2 | A | 60.08 | 3.38 / 4.97 / 6.02 | 1.94 | 8.69 / 10.32 / 11.47 | 12.4 / 14.9 / 19.2 |
| 120 fps | 1 | B | 119.79 | 2.98 / 3.99 / 6.89 | 0.47 | 8.66 / 10.56 / 12.61 | 14.2 / 16.3 / 17.6 |
| 120 fps | 1 | A | 120.09 | 2.84 / 4.23 / 4.75 | 1.43 | 8.54 / 10.39 / 11.45 | 13.6 / 15.7 / 17.1 |
| 120 fps | 2 | A | 120.11 | 3.01 / 4.24 / 4.69 | 1.43 | 8.45 / 10.20 / 11.20 | 13.3 / 15.2 / 16.3 |
| 120 fps | 2 | B | 119.91 | 2.82 / 3.41 / 4.16 | 0.08 | 8.21 / 9.59 / 10.71 | 13.2 / 15.1 / 16.0 |
| Quiet | 1 | A | 60.11 | 3.04 / 5.22 / 6.42 | 1.96 | 9.80 / 12.31 / 13.98 | 15.0 / 18.1 / 20.8 |
| Quiet | 1 | B | 60.08 | 2.90 / 3.50 / 7.30 | 0.09 | 9.66 / 11.44 / 14.16 | 12.6 / 16.2 / 18.9 |

Averaged over the rounds, end to end p95 fell from 10.66 to 10.02 ms beside the other window, from 10.30 to 10.08 ms at 120 fps and from 12.31 to 11.44 ms on the quiet desktop; picture age p95 fell from 16.1 to 15.0 and from 18.1 to 16.2 ms, and at 120 fps was 15.7 against 15.4 ms, within the run spread. Publish to claim p95 fell from 1.4 to 2.3 ms to under 0.5 ms in four of the five B runs. The cost: at 120 fps B claimed 119.79 and 119.91 frames a second against 120.09 and 120.11, about one frame in 500 (late claims 0.9 and 0.3 %), and round 1 beside the other window had a higher end to end p99 (17.16 against 14.60 ms) that round 2 did not repeat (10.26 against 11.47). The last fix ran in the model and the unit tests only. **Kept.** Raw runs: `C:\src\butterpollo-release\claim-wait\runs` (`e2e-f1-*`, `e2e-f2-*`).

## November 1: fixed-rate claims that waited 1 to 3 ms after publish

The record behind [holding a frame for the fresher one](#november-1-holding-a-frame-for-the-fresher-one-across-wakes-not-kept) showed main's fixed-rate claims waiting 1 to 3 ms after publish for 12 to 16 % of frames: publish to claim p95 1.9 to 2.0 ms, host total p95 4.8 to 5.0 ms, and every leg at 60.07 to 60.10 claims a second (1080p60, the motion strip at 120 Hz on the 240 Hz primary). The wait itself is the arrival pacer's credit, as intended. The credit had been spent by an early claim. A 120 Hz game updates twice per stream period, and the source phase, folded over the whole period, saw two peaks of half the support each and never learned it. Any picture off the game's cadence was then claimed once the 0.75-period spacing allowed it: a game frame that missed one 240 Hz refresh and came 4.2 ms late, or another window's update ([next section](#november-1-another-windows-updates-beside-a-120-hz-game-at-60-fps)). Each such claim spent credit about 12.5 ms after the last one, and the claims after it waited 0.5 to 2 ms for credit, because for a faster source the credit refills exactly one claim per period and the grace allowance refills 0.1 frame a second. In a model of the pacer (the game's frames on a 240 Hz grid, each with a second composition, published on the capture worker's 0.5 ms poll), a missed refresh every 7 to 29 frames gave 60.10 to 60.12 claims a second, 25 to 34 % of frames held 0.5 to 2 ms and a picture age p95 of 3.2 to 10 ms.

rc.2's clean runs (publish to claim p95 0.06 ms, host total p95 3.3 to 3.4 ms) were not cleaner code. The fixed-slip runs ran beside Rust builds on this PC, with the strip missing refreshes and other windows composing; the rc.2 runs have no load record. In the A/B below, which held the build lock so no build ran beside it, main's waits came with other windows' updates (13 to 34 % of frames) and stayed at 0.2 to 0.7 % in the CPU-load leg and the first quiet leg: eight busy loops did not make the strip miss refreshes the way a build had. No bisect was needed.

Fix (the first two commits of the change; the review fixes are in [the final build](#november-1-fixed-rate-pacing-after-review-final-build)): for a source updating 2 to 4 times a stream period, the source phase folds over one update (details in the next section). A picture half a game update off the phase now waits for the game's next frame instead of taking the claim. The phase path's 1.25-period bound now gives a frame due right at it the 1 ms notice the prediction path has: a cutoff right at the bound made the claim take the frame before, 12.5 ms old. In the model the missed refreshes then gave 60.00 to 60.05 claims a second and a picture age p95 of 1.2 to 1.5 ms. On hardware, in the legs where frames had been held more than 0.5 ms, the share fell from 29.2, 32.7, 13.2 and 33.8 % to 0.2, 0.3, 1.7 and 2.2 %, and host total p95 fell from 5.03, 5.38, 4.47 and 5.63 ms to 3.14, 3.25, 3.38 and 3.36 ms (table in the next section). **Kept.**

## November 1: another window's updates beside a 120 Hz game at 60 fps

Same record: in legs where other windows added about 30 compositions a second, 37 to 53 % of claims came in alternating 12.5 and 20.8 ms gaps, and picture age p95 was 4 ms higher. Cause: as in the section above, the phase of a game updating twice per stream period was never learned. Each update of another window (often on the 240 Hz display's other refresh, half a game update off) was claimed at the 0.75-period spacing limit. That claim showed the game's previous frame, the game's next frame 4 ms later waited a whole period, and the spent credit held the claims after it.

The source phase now learns the multiple from the captures. It takes the largest multiple, 2 to 4, whose densest phase has a capture near it in at least 80 % of the cycles of each of the period's updates; otherwise it learns the phase over the whole period, as before. The picture interval only sets the upper limit, and a lower limit takes over after 250 ms.

A first version took the multiple from the picture interval alone. Other windows' updates and late second compositions split pictures, and the interval's median flickered between 2, 3 and 1. On a replay of a traced leg's captures (a 120 Hz strip beside a 90 fps window, 137 sources a second), that version still claimed 60.111 frames a second with 20.6 % held; the current one claims 60.037 with 0.3 % held and 0.6 % uneven gaps. Counting each update of the period separately matters when the other window updates 50 to 70 times a second: together with the game's frames those updates filled 80 % of the quarter-period cycles, and up to 14 % of claims showed the other window's update.

An off-phase update of a 2 to 4 times source may wait until a radius short of the game's next frame. A quarter period was too short: after an update on the other refresh, the next game frame came 4.1 to 5.3 ms later. With focus labels (VRR) the limit comes from the focus window's picture interval, so another window at 240 Hz beside the game cannot become the phase.

In the model, another window at 10 to 70 updates a second beside a 120 Hz game took 0.0 to 0.2 % of claims (7 to 39 % before), and picture age p95 was 0.56 ms (up to 8 ms before). Regression tests cover the two models, the multiples learned from 60, 90, 120, 180 and 240 Hz captures, and the limit's hold.

Setup: `e2e.py --codec h264|hevc --mode 1920x1080x60 --seconds 30 --record --skip-first 3` with an isolated test host (WGC display capture of the 240 Hz primary, the strip at 120 Hz), one leg per arm, interleaved. A is main at `609f0ca7c` (the commits since touch only 4K slice delivery and AMF readback, off by default at 1080p), and B is A with both commits; both are release builds in the 3.1.1 package. Leg conditions:

- Other window: ffplay drawing `testsrc2` at 30 or 90 fps in a 480x270 window on the primary.
- CPU load: eight Python busy loops.
- VRR: `--vrr --motion-script 60 --config minimum_fps_target=20` (HEVC), with ffplay at 240 fps beside the strip.

Column meanings:

- Held: claimed more than 0.5 ms after publish.
- Uneven: claim gaps outside 14.5 to 19 ms.
- Game frame steps: consecutive claims whose strip frame numbers are not 2 apart (each claim should show every other game frame).
- End to end: from the game's Present to the decoded frame.
- Picture age: from the client.
- Sources/s: the mean of the host's 5 s source rate.

A test host that dies leaves its ETW present session behind, and the next host's present tracking then fails with error 183. The script stops such sessions before each leg.

| Leg | Arm | Sources/s | Claims/s | Held | Uneven | Game frame steps | Host total p50 / p95 | End to end p50 / p95 | Picture age mean / p95 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| H.264 CPU load | A | 124 | 60.028 | 0.2 % | 0.2 % | 0 | 2.90 / 3.17 | 8.22 / 8.94 | 11.6 / 12.8 |
| H.264 CPU load | B | 125 | 60.020 | 0.2 % | 0.1 % | 0 | 2.90 / 3.19 | 8.31 / 8.86 | 11.4 / 12.5 |
| H.264 other 30 fps | B | 133 | 60.036 | 0.2 % | 0.3 % | 5 | 2.87 / 3.14 | 8.22 / 9.14 | 9.7 / 11.2 |
| H.264 other 30 fps | A | 126 | 60.117 | 29.2 % | 3.9 % | 97 | 3.03 / 5.03 | 9.27 / 11.36 | 13.6 / 16.7 |
| H.264 other 90 fps | A | 137 | 60.120 | 32.7 % | 9.4 % | 270 | 3.12 / 5.38 | 9.07 / 11.28 | 11.2 / 15.7 |
| H.264 other 90 fps | B | 137 | 60.010 | 0.3 % | 0.2 % | 0 | 2.93 / 3.25 | 8.82 / 9.77 | 11.2 / 12.7 |
| HEVC quiet 1 | A | 125 | 60.030 | 0.7 % | 0.2 % | 4 | 2.85 / 3.14 | 9.28 / 10.24 | 11.5 / 13.0 |
| HEVC quiet 1 | B | 133 | 59.985 | 1.6 % | 2.6 % | 246 | 2.87 / 3.25 | 9.24 / 10.49 | 10.8 / 18.9 |
| HEVC quiet 2 | B | 232 | 60.114 | 1.7 % | 8.9 % | 91 | 2.87 / 3.38 | 9.31 / 10.27 | 12.9 / 16.4 |
| HEVC quiet 2 | A | 152 | 60.127 | 13.2 % | 3.7 % | 66 | 2.91 / 4.47 | 9.39 / 11.20 | 13.0 / 17.6 |
| HEVC quiet 3 | A | 143 | 60.129 | 33.8 % | 31.2 % | 358 | 3.06 / 5.63 | 9.59 / 12.60 | 14.8 / 19.9 |
| HEVC quiet 3 | B | 190 | 60.096 | 2.2 % | 5.5 % | 55 | 2.86 / 3.36 | 9.26 / 10.09 | 11.6 / 15.9 |
| HEVC VRR | B | 102 | 60.112 | 20.4 % | 15.0 % | - | 3.02 / 5.79 | 9.76 / 13.00 | 16.0 / 25.1 |
| HEVC VRR | A | 101 | 60.128 | 42.2 % | 19.0 % | - | 3.33 / 7.68 | 10.29 / 14.35 | 21.0 / 28.0 |

With another window beside the strip, B kept the game's every other frame (0 and 5 irregular steps against 97 and 270), and claims fell to the stream rate. End to end p95 fell by 1.5 to 2.2 ms and picture age p95 by 3.0 to 5.5 ms. The CPU-load pair was level.

The first quiet pair is where B measured worse: picture age p95 18.9 against 13.0 ms, though its mean was 0.7 ms lower. In that leg the strip itself rendered closer to composition (render to present 3.1 ms, against 4.6 ms in A's leg) and missed compositions. The capture at the game's slot then held the previous strip frame (render to present 11.5 ms, one game frame more). B also showed 246 irregular game frame steps against A's 4. Review later found the cause in B: a learned phase stayed valid for three stream periods, so after the game's frames moved a refresh or missed several in a row, B held the shifted frames to its 1.25-period bound. [The final build](#november-1-fixed-rate-pacing-after-review-final-build) ages a phase out after three of the source's own updates. No other leg in either arm had that render timing.

The second and third quiet pairs were rerun to check that leg. The third ran A then B, each 30 s. In both, other activity on the desktop added 18 to 107 sources a second (the PC was in use), so neither pair was as quiet as the first. B was ahead in both: end to end p95 was 10.27 and 10.09 ms against 11.20 and 12.60, and picture age p95 was 16.4 and 15.9 ms against 17.6 and 19.9. In the third pair the strip rendered 3.6 ms before composition in B's leg, about as close as in the first pair's B leg, and B showed 55 irregular game frame steps against A's 358. B was also ahead in the VRR pair, which is not a fixed-rate path.

Round 1, with only the first commit, cut held frames in the 30 fps leg to 7.0 %. Its CPU-load leg ran into another window at 157 sources a second and held 29.7 %: the median flicker that the second commit removes. **Kept.** Raw runs: `C:\src\butterpollo-release\claim-wait\runs` (`e2e-ab2-*`, `e2e-ab3-*`, `e2e-ab4-*`).

## November 1: AV1 screen-content tools and high-motion quality boost (left as they were)

Whether AMF's AV1 screen-content tools (`Av1ScreenContentTools`, `Av1PaletteMode`, `Av1ForceIntegerMv`) and the high-motion quality boost (`HighMotionQualityBoostEnable`, `HevcHighMotionQualityBoostEnable`, `Av1HighMotionQualityBoost`) give a better picture at the same bitrate without encode time. None was changed: the driver already keeps palette coding on, and nothing else paid.

Probe (RX 7900 XT, each property set and read back; the encoder's settings line now lists all six): every codec accepted every property and kept the value set. Unset, the driver has the high-motion boost off on all three codecs and, for AV1, screen-content tools on, palette mode on and integer motion vectors off. The host writes none of them unless `amd_high_motion_quality_boost` or `amd_av1_screen_content` is set.

Setup: `amf_quality` (release, each frame encoded on its own), 1920x1080 at 60 fps, Rec.709 limited, one arm per property, with the default run first and again last. Text: `chroma_fixtures.py` editor, browser and spreadsheet scenes (90 frames: still, scrolling 6 px a frame, still) at 6 Mbps requested (mostly still pictures, so 0.7-2.8 Mbps came out). Game: 300 frames each of Xiph's GTAV (from 30 s, a plane over a runway) and CSGO (from 30 s, a firefight) at 12 Mbps. Scores are FFmpeg PSNR and SSIM per plane of the decoded 4:2:0 picture against the source in 4:2:0, chroma included. AV1's palette mode and integer motion vectors were set through `probe_amf_properties`. The two default runs gave bit-identical streams, so quality has no run noise; their encode time spread was at most 0.11 ms at p50 and 0.33 ms at p95. Other lanes' builds ran beside some arms.

Change against the default. Bitrate is the actual bitrate; encode time is p50 / p95 in ms.

| Codec, arm | Content | Bitrate | ΔPSNR Y / U / V dB | ΔSSIM Y ×10⁻³ | Encode Δ p50 / p95 |
| --- | --- | ---: | --- | ---: | --- |
| AV1, screen-content tools off | editor | +1.6 % | +0.06 / +0.09 / +0.12 | -0.29 | +0.03 / -0.10 |
| | browser | +3.3 % | -0.21 / -0.10 / +0.03 | -0.52 | +0.08 / +0.12 |
| | sheet | +5.8 % | -0.13 / +0.07 / +0.04 | -1.90 | +0.29 / +0.28 |
| | GTAV, CSGO | 0, +0.1 % | -0.01 to +0.01 | 0, +0.07 | +0.20 / +0.31, 0 / -0.22 |
| AV1, palette off | all five | same sizes and scores as screen-content tools off | | | -0.08 to +0.12 / -0.27 to +0.21 |
| AV1, integer motion vectors forced | editor, browser, sheet | -0.7 to -1.1 % | -0.05 to +0.04 | -0.06 to +0.01 | -0.09 to +0.08 / -0.15 to +0.01 |
| | GTAV | +5.5 % | +0.01 / +0.13 / -0.01 | -0.05 | +0.12 / +0.12 |
| | CSGO | -0.6 % | **-0.87 / -0.38 / -0.50** | **-18.05** | 0 / -0.14 |
| AV1, high-motion boost | all five | -0.1 to +0.2 % (sheet +54.8 %) | -0.06 to +0.06 | -0.02 to +0.04 | **+0.24 to +0.39 / +0.18 to +0.58** |
| HEVC, high-motion boost | all five | 0 (editor -0.1 %, sheet +4.9 %) | 0 (sheet +0.03 to +0.06) | 0 (sheet +0.19) | **+0.24 to +0.28 / +0.18 to +0.37** |
| H.264, high-motion boost | all five | bit-identical streams | 0 | 0 | **+0.59 to +0.72 / +0.35 to +1.05** |

- Screen-content tools on this driver come down to palette coding: palette off gave the same sizes and scores as the switch off. They stay on, as the driver has them: off cost 1.6-5.8 % more bits on text, with lower luma on the browser and spreadsheet, and changed nothing on game content.
- Forced integer motion vectors: neutral on text, 5.5 % more bits on GTAV and 0.87 dB less luma on CSGO. Left off.
- High-motion boost: bit-identical H.264 streams everywhere and bit-identical HEVC streams on GTAV, CSGO and the browser, at 0.24-0.72 ms more encode time per frame at p50 (above the 0.11 ms spread). That is latency without a picture gain, as the October sweeps found (0.2-1.1 ms). Left off; `amd_high_motion_quality_boost` stays opt-in.

Regression test: `settings_log_queries_screen_content_and_high_motion_tools` (the settings line reads all six back, per codec).

Stream check with these settings (`e2e.py --mode 1920x1080x60 --seconds 30 --hw-decoder d3d11va`, isolated test host, the 3.1.1 package with this build's host): AV1 passed with 1769 of 1769 frames decoded, 60.0 fps steady, no long intervals and picture age p95 11.4 ms. HEVC passed with 1791 of 1791 decoded, 60.1 fps, no long intervals and picture age p95 16.9 ms. The host's settings line read back screen-content tools 1, palette 1, integer motion vectors 0 and high-motion boost 0 (AV1), and high-motion boost 0 (HEVC).
## November 1: packed 4:4:4 as the Reference default, RX 7900 XT

The 3.x track "Packed 4:4:4 as the Reference default" ([plan](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/rubylight-3.0-plan.md)) asked for text and UI fixture measurements before the Reference preset turns packed 4:4:4 on. The [October 23 run](performance/2026-10.md#october-23-420-against-packed-444-on-text-and-ui-and-afmf-capture-b3-b7-measured-on-the-780m) was the 780M; this one is the RX 7900 XT, with three more scenes. **Verdict: the default stays.** Packed 4:4:4 is much better on still text and UI from a 5 Mbit/s target up, and reaches 4:2:0's best picture at about the same bitrate 4:2:0 spends, but it adds 1.2 ms (1080p) and 2.0 ms (1440p) of encode time at the median, before any decode cost (0.7 and 1.2 ms on the 780M; not measured on this card). A preset default may not add that much latency, so `stream_presets.json` is unchanged and packed 4:4:4 stays the separate **Full chroma** choice.

**Fixture.** Six deterministic 90-frame scenes from `chroma_fixtures.py` (30 frames still, 30 scrolling 6 px a frame, 30 still), all synthetic with ClearType-style sub-pixel text in the Windows fonts: the code editor, browser article and spreadsheet of October 23, and three new ones: `terminal` (build and test output in ANSI colours, 14 px Consolas, on black), `colors` (coloured text on coloured swatches at 9, 11, 13, 16, 20 and 28 px in Segoe UI, Calibri, Consolas and Arial) and `desktop` (wallpaper, icons, taskbar and a settings window whose page scrolls). 1920x1080 and 2560x1440; 8-bit HEVC through AMF (`amf_quality`, 60 fps, Rec.709 limited, `--csc-mode 2`; packing 0 = 4:2:0, 1 = packed 4:4:4); targets 5, 20 and 50 Mbit/s; one encode per cell, 72 runs. RX 7900 XT (driver 32.0.32015.7029), release build of `amf_quality` from main at 609f0ca7c plus an `encode_p50_ms` field, GPU-LOCK held. Scoring is `chroma_quality.py score` as on October 23 (13 sampled frames against the source in full-resolution YCbCr and RGB; "settled" is frame 89, "scroll" the sampled scroll frames, "first" frame 0). Encode time is `amf_quality`'s per-frame latency from the colour conversion and packing to the bitstream, so the packing is in it. Each row is the mean of the six scenes.

| Size | Target (Mbit/s) | Mode | Actual (Mbit/s) | Settled Y / U / V (dB) | Settled RGB (dB) | Scroll RGB (dB) | First frame RGB (dB) | Settled U SSIM | Encode mean / p50 / p95 (ms) |
| --- | ---: | --- | ---: | --- | ---: | ---: | ---: | ---: | --- |
| 1080p | 5 | 4:2:0 | 1.6 | 49.1 / 36.3 / 36.6 | 32.3 | 32.2 | 28.0 | 0.935 | 3.65 / 3.30 / 4.22 |
| 1080p | 5 | packed | 5.1 | 43.3 / 43.3 / 43.3 | 37.9 | 32.0 | 26.3 | 0.947 | 4.82 / 4.48 / 5.48 |
| 1080p | 20 | 4:2:0 | 3.2 | 58.0 / 36.5 / 36.9 | 32.7 | 32.6 | 31.4 | 0.940 | 3.64 / 3.33 / 4.36 |
| 1080p | 20 | packed | 13.5 | 53.6 / 50.6 / 50.6 | 45.7 | 37.0 | 34.3 | 0.992 | 4.81 / 4.49 / 5.48 |
| 1080p | 50 | 4:2:0 | 4.1 | 59.0 / 36.6 / 36.9 | 32.7 | 32.7 | 31.7 | 0.941 | 3.62 / 3.27 / 4.32 |
| 1080p | 50 | packed | 26.2 | 56.6 / 55.8 / 55.8 | 49.7 | 41.9 | 38.3 | 0.998 | 4.85 / 4.50 / 5.42 |
| 1440p | 5 | 4:2:0 | 2.2 | 49.5 / 37.3 / 37.6 | 33.3 | 33.2 | 27.4 | 0.943 | 4.85 / 4.50 / 5.39 |
| 1440p | 5 | packed | 5.8 | 41.1 / 42.0 / 42.1 | 36.3 | 31.8 | 26.1 | 0.928 | 7.03 / 6.49 / 9.04 |
| 1440p | 20 | 4:2:0 | 3.4 | 57.0 / 37.5 / 37.9 | 33.7 | 33.6 | 32.2 | 0.948 | 4.85 / 4.46 / 5.54 |
| 1440p | 20 | packed | 12.9 | 48.2 / 46.3 / 46.3 | 41.4 | 36.1 | 32.4 | 0.976 | 6.94 / 6.54 / 7.39 |
| 1440p | 50 | 4:2:0 | 5.8 | 59.9 / 37.6 / 37.9 | 33.8 | 33.7 | 32.8 | 0.949 | 4.97 / 4.41 / 6.34 |
| 1440p | 50 | packed | 29.0 | 57.0 / 54.5 / 54.5 | 49.2 | 40.9 | 39.4 | 0.997 | 6.93 / 6.53 / 7.53 |

Per scene at a 20 Mbit/s target, settled RGB 4:2:0 against packed (actual Mbit/s in brackets): 1080p browser 34.5 against 48.1 dB (2.2 against 11.6), colors 24.5 against 38.4 (5.2 against 20.6), desktop 37.1 against 49.7 (1.2 against 9.0), editor 34.1 against 45.7 (3.7 against 13.3), sheet 32.7 against 45.4 (4.5 against 15.4), terminal 33.4 against 47.2 (2.7 against 11.4); 1440p browser 35.5 against 43.8, colors 24.4 against 32.0, desktop 38.5 against 46.7, editor 35.3 against 41.9, sheet 33.7 against 41.2, terminal 34.7 against 43.0.

**Bitrate for equal quality.** 4:2:0 stops improving: its best settled RGB over all three targets is 24.4 to 38.6 dB per scene, and the encoder spends at most 1.8 to 10.9 Mbit/s on reaching it. Packed 4:4:4 passes that best value with its lowest run in 10 of the 12 scene and size pairs (at 3.7 to 7.4 Mbit/s actual), and needs 11.8 Mbit/s (1440p colors, against 10.9 for 4:2:0) and 6.0 Mbit/s (1440p sheet, against 7.5) in the other two. So for the same settled text quality packed 4:4:4 needs about the bitrate 4:2:0 uses, and every packed run above that is quality 4:2:0 cannot reach at any bitrate.

Hardware decode was not measured on this card: the D3D11VA bench (the October 23 method, bitstreams concatenated 10 and 40 times) waited over an hour for GPU-LOCK behind other lanes' A/B runs and was dropped, since the encode cost alone decides the question. The 780M's figures stand as the only decode evidence: +0.69 ms at 1080p and +1.21 ms at 1440p for the packed picture of twice the height.

**What it shows.**

- **Still text and UI gain a lot.** From a 5 Mbit/s target packed 4:4:4 is 3.0 to 5.6 dB higher in settled RGB, at 20 Mbit/s 7.7 to 13.0 dB and at 50 Mbit/s 15.4 to 17.0 dB; chroma (U) SSIM goes from 0.940 to 0.992 at 1080p, 20 Mbit/s. Coloured text on coloured swatches is the hardest case for 4:2:0: 24.4 dB settled at every target, against 38.4 dB packed at 1080p, 20 Mbit/s.
- **Scrolling and the first frame gain less.** At a 5 Mbit/s target scroll RGB is 0.2 dB (1080p) and 1.4 dB (1440p) lower with packed 4:4:4 and the first frame 1.3 to 1.7 dB lower; at 20 Mbit/s scroll is 2.5 to 4.4 dB higher and the first frame 0.2 to 2.9 dB higher. The 1440p colors scene scrolls 1.6 dB worse packed even at 20 Mbit/s.
- **Cost.** Encode p50 +1.16 to 1.23 ms at 1080p (3.3 to 4.5 ms) and +2.0 to 2.1 ms at 1440p (4.5 to 6.5 ms), p95 +1.1 to 1.3 ms and +1.2 to 3.7 ms. The encode increase matches the 780M's (+1.2 and +2.1 ms), so a faster card does not shrink it. The stream also spends 4 to 6 times the bits at a 20 or 50 Mbit/s target, because 4:2:0 stops spending on these mostly still scenes.

**Why the default stays.** The rule for defaults then was no added latency, and about 1 ms at most for an opt-in mode. Packed 4:4:4 adds 1.2 ms (1080p) or 2.0 ms (1440p) of encode alone, before the decode above and the client's reconstruction shader (not measured), so it does not qualify even for the Reference preset. With the 780M's decode figures the two stages add about 1.9 ms at 1080p and 3.2 ms at 1440p. The advertisement is also host-wide (`experimental_packed_444`, probed at startup) and only a Nightjar client with its own **Full chroma** option on asks for the packing, so a per-stream preset value could not switch it on for a client by itself. Clients that can receive it today: Nightjar Android and Nightjar desktop, each behind its **Full chroma** option (off by default), and only while the host offers it; stock Moonlight never requests the packing and always gets 4:2:0.

**Not measured.** Hardware decode on the RX 7900 XT, the Nightjar reconstruction shader, a real stream end to end (no loopback stream was run once the encode cost decided it), AV1, 10-bit and the layered packing on this card, and real desktop capture instead of synthetic scenes. Raw runs: `C:\src\b3-ref\out` (`runs.jsonl`, `scores.jsonl` and the bitstreams); fixtures from `python rust/release/chroma_fixtures.py C:\src\b3-ref\fixtures --size <size> --kind all`.
## November 1: PyroWave send spread with and without a link hint

Question: why does sending take about 9 ms of each 16.7 ms PyroWave frame in the loopback timing record ([rc.2](performance/2026-10.md#october-26-300-rc2-against-the-published-numbers): 8.90 / 9.20 / 9.48 ms), most of the host total?

**Cause: the test client sends no pacing hint.** `e2e.py`'s receiver is plain moonlight-common-c, which sends neither `x-ss-video[0].pyrowaveLinkMbps` nor `pyrowavePaceMbps`. Without a hint the host does not know the client's path, so it paces PyroWave at 1.25 times the stream's wire budget (`pyrowave_route_rate_bps`), not at its own link. A frame of budget size then takes about 80 % of the frame interval at any bitrate. A wired client that reports its link is paced at 95 % of the slower link, and a calibrated pace hint wins over that. Nightjar on Android and desktop sends the link hint on wired routes by default, so Nightjar on a wired link already gets the short spread; no host change was made. Stock Moonlight and clients on Wi-Fi keep the 1.25 times the budget pace.

**Method.** RX 7900 XT, the v3.1.1 release package (host code unchanged since), isolated test host on loopback, `e2e.py --record --skip-first 5`, PyroWave 1920x1080 at 60 fps, 45 s per arm, one run each, order no hint 20, hint 20, no hint 400, hint 400. The hint arms set `pacing_max_bitrate_kbps=950000`, the pace a 1 GbE link hint (`pyrowaveLinkMbps=1000`) gives, since the test client cannot send the attribute. Median / p95 / p99 in ms; every run decoded all frames (2687 to 2693) at 60.0 to 60.1 fps, with no host replacements, no missing packets and no FEC loss reports.

| Arm | Host sent | Send (first to last packet) | Host total | End to end |
| --- | --- | --- | --- | --- |
| 20 Mbps (granted 18.7), no hint | 15.4 Mbit/s | 8.69 / 9.19 / 9.37 | 9.76 / 10.30 / 10.41 | 11.02 / 11.61 / 11.88 |
| 20 Mbps, link hint | 15.4 Mbit/s | **0.06 / 0.07 / 0.09** | **1.07 / 1.33 / 2.37** | **2.35 / 2.73 / 3.57** |
| 400 Mbps, no hint | 242 Mbit/s | 6.76 / 7.15 / 7.46 | 8.46 / 10.56 / 11.79 | 9.96 / 12.06 / 13.18 |
| 400 Mbps, link hint | 247 Mbit/s | **3.91 / 4.36 / 4.60** | **5.65 / 7.60 / 8.57** | **7.05 / 8.97 / 10.00** |

With the hint, end to end drops 8.7 ms at the median at 20 Mbps and 2.9 ms at 400 Mbps. Encode and decode times did not change. At 400 Mbps the spread that remains is the frame's size at 950 Mbps (about 4.1 Mbit a frame). So the 9 ms in the rc.2 record and in earlier loopback PyroWave records comes from the test client, not from what a wired Nightjar gets. Loopback has no loss, so these runs say nothing about bursts on a slower port; no pacing code changed, so no bottleneck or Wi-Fi run was made. Raw runs: `C:\src\butterpollo-release\pw-pace`.
## November 1: holding a frame for the fresher one across wakes (not kept)

In the October 26 timing record of 3.0.0-rc.2 (H.264 and HEVC at 1080p60, the motion strip at 120 Hz), four of six runs held frames about a frame period between publish and claim for the whole stream: 5.9 to 43.8 % of claims came more than 4 ms after the frame was published, most of them 7 to 8.5 ms, and host total p95 was 8.9 to 11.0 ms against 3.3 to 3.4 ms in the other two runs. The record points at the arrival pacer. When the next picture is due just after a claim is allowed, the pacer waits for it, but the host's loop decides again on every wake that leaves the capture unchanged (encoder output polls, recovery and menu signals). Once the claim was allowed, that second decision took the frame in hand without looking at the prediction, shortly before the fresher one arrived. In a model of the pacer with a 120 Hz source and extra wakes every 0.5 to 2 ms, 45 to 53 % of claims were that late, and none without the extra wakes. Commit `3bdae52db` held the frame until its wait ended unless a fresher capture replaced it; in the model no claim was late.

Setup: `e2e.py --codec h264|hevc --mode 1920x1080x60 --seconds 45 --record --skip-first 3` with an isolated test host (WGC display capture of the 240 Hz primary, the strip at 120 Hz); the VRR pair adds `--vrr --motion-script 60 --config minimum_fps_target=20` (HEVC). A is main at `609f0ca7c`, B is A with the hold, each in the 3.1.1 package; the first pairs ran A B B A and the second B A A B. Late claims and host total are from the timing record (late: claimed more than 4 ms after publish), end to end from the client's frames joined on the shared clock (it ends when decoding ends), picture age from the client. Sources/s is the mean of the host's 5 s `stream timings` source rate: other windows on the desktop added compositions in some legs.

| Leg | Arm | Sources/s | Late claims | Host total p50 / p95 / p99 | Publish to claim p95 / p99 | End to end p50 / p95 / p99 | Picture age mean / p95 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| H.264 1 | A | 135 | 0.1 % | 2.95 / 5.04 / 6.09 | 1.99 / 3.02 | 6.50 / 8.65 / 9.74 | 12.6 / 15.6 |
| H.264 1 | B | 147 | 0.3 % | 3.04 / 5.30 / 6.29 | 2.45 / 3.34 | 7.11 / 9.21 / 10.43 | 14.5 / 19.5 |
| H.264 2 | B | 124 | 0.0 % | 3.01 / 4.75 / 5.52 | 1.47 / 2.48 | 7.13 / 8.85 / 9.94 | 12.6 / 15.1 |
| H.264 2 | A | 124 | 0.0 % | 3.02 / 4.83 / 5.75 | 1.94 / 2.48 | 7.13 / 8.83 / 9.71 | 13.8 / 16.2 |
| HEVC 1 | B | 132 | 0.1 % | 2.94 / 4.98 / 5.96 | 2.00 / 2.98 | 9.15 / 11.65 / 13.05 | 15.1 / 18.3 |
| HEVC 1 | A | 154 | 0.1 % | 3.02 / 4.91 / 5.78 | 1.98 / 2.96 | 8.96 / 11.65 / 12.80 | 16.2 / 22.2 |
| HEVC 2 | A | 153 | 0.1 % | 3.08 / 4.97 / 5.85 | 1.98 / 2.97 | 9.33 / 11.66 / 12.87 | 16.0 / 22.4 |
| HEVC 2 | B | 125 | 0.0 % | 2.94 / 4.78 / 5.79 | 1.83 / 2.49 | 9.05 / 11.28 / 12.29 | 12.9 / 15.9 |
| HEVC VRR | A | 182 | 0.3 % | 2.95 / 3.43 / 3.67 | 0.07 / 0.10 | 9.16 / 11.16 / 11.64 | 19.1 / 26.4 |
| HEVC VRR | B | 183 | 0.4 % | 2.98 / 3.43 / 3.60 | 0.07 / 0.09 | 9.14 / 11.11 / 11.70 | 19.4 / 26.5 |

On main the tail did not come back: A's late claims were 0.0 to 0.1 % in all four fixed-rate legs, so the hold had nothing to remove. Averaged per codec, B's host total p95 / p99 was 5.03 / 5.91 ms against A's 4.94 / 5.92 for H.264 and 4.88 / 5.88 against 4.94 / 5.82 for HEVC; end to end p95 / p99 was 9.03 / 10.19 against 8.74 / 9.73 (H.264) and 11.47 / 12.67 against 11.66 / 12.84 (HEVC). The VRR pair was level, and every leg ran at 60.07 to 60.10 fps, with distinct frames within 0.03 per second of that in every fixed-rate leg. Which change since rc.2 removed the tail was not measured. **Not kept** (reverted).

Two things this record shows besides the hold. Legs where other windows added about 30 compositions a second (147 to 154 sources/s, on both builds) claimed 37 to 53 % of frames in alternating 12.5 and 20.8 ms gaps and had a picture age p95 of 19.5 to 22.4 ms; legs at 124 to 135 sources/s claimed 0 to 3 % that way at 15.1 to 18.3 ms. And main's fixed-rate claims wait 1 to 3 ms after publish for 12 to 16 % of frames (publish to claim p95 1.9 to 2.0 ms, host total p95 4.8 to 5.0 ms), where rc.2's clean runs claimed at once (p95 0.06 ms, host total p95 3.3 to 3.4 ms). Neither was investigated here; both are in the two sections above ([claim waits](#november-1-fixed-rate-claims-that-waited-1-to-3-ms-after-publish), [another window's updates](#november-1-another-windows-updates-beside-a-120-hz-game-at-60-fps)).
## November 1: slice delivery by picture size

`video_slice_delivery = 4` against `off` by picture size, to choose when the host turns slice delivery on by itself. Verdict: **kept on for 4K-size pictures** (`auto`, the new default: four blocks from three quarters of 4K's pixels, 3840x2160, 4096x2160 and 5120x1440); 1440p and 1080p stay whole.

**Fixture.** RX 7900 XT, the 3.1.1 release package (main at 609f0ca7c has the same slice code), isolated host on port 48523, WGC capture of the physical 5120x1440 monitor, the moonlight-common-c receiver (stock Moonlight's protocol library) decoding with D3D11VA, `e2e.py --record --noise-height 1024 --seconds 45 --skip-first 2`, HEVC, 80 Mbps (1080p60: 40 Mbps), `--config video_slice_delivery=off|4`. "Paced" adds `pacing_max_bitrate_kbps=160000`, twice the bitrate, which is the rate the host picks for a client that reports `clientWireless` (Nightjar on Wi-Fi). The arms of a case ran back to back, off first, one run each. The 4K cases got a second pair in the other order (4 first) for their borderline tails, and 4K60 loopback two more pairs after the user's game load dropped. The user was playing a game on the PC through the first two pairs, so their absolute times sit about 1 ms above October 23's; the difference between arms is what counts. Every run: exit 0, every received frame decoded, no overflow, "never finished", lost-last-slice or later-slice picture type warning in the host log.

| Case | Arm | Frames | end_to_end median / p95 / p99 (ms) | encode median | overlap median | send median | assemble median | fps |
| --- | --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 4K60 | off | 2693 | 13.37 / 19.73 / 21.58 | 5.94 | none | 1.04 | 1.08 | 60.2 |
| | 4 | 2659 | 12.20 / 20.07 / 26.60 | 5.77 | 1.76 | 0.08 | 2.01 | 59.0 |
| 4K60 paced | off | 2649 | 18.82 / 25.95 / 32.08 | 5.90 | none | 7.57 | 6.43 | 59.5 |
| | 4 | 2702 | 17.83 / 23.98 / 27.50 | 5.66 | 2.07 | 6.11 | 8.20 | 60.0 |
| 1440p120 | off | 5360 | 6.40 / 7.83 / 9.11 | 3.06 | none | 0.07 | 0.18 | 120.1 |
| | 4 | 5377 | 6.08 / 7.64 / 9.97 | 2.98 | 0.82 | 0.07 | 0.97 | 119.8 |
| 1440p120 paced | off | 5347 | 9.01 / 11.81 / 16.53 | 3.07 | none | 3.50 | 2.61 | 117.9 |
| | 4 | 5323 | 9.11 / 10.84 / 12.30 | 2.96 | 0.91 | 2.92 | 3.85 | 120.0 |
| 1080p60 | off | 2696 | 6.59 / 12.80 / 15.96 | 2.55 | none | 0.07 | 0.20 | 60.1 |
| | 4 | 2653 | 6.29 / 13.79 / 22.08 | 2.85 | 0.46 | 0.09 | 0.70 | 58.4 |

Second pairs, 4 first (`ab3` under the game, `ab4` and `ab5` with less load):

| Case | Pair | Arm | Frames | end_to_end median / p95 / p99 (ms) | encode median | overlap median | send median | assemble median | fps |
| --- | --- | --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 4K60 | ab3 | 4 | 2687 | 11.91 / 20.23 / 33.07 | 5.83 | 1.80 | 0.08 | 2.04 | 58.4 |
| | | off | 2707 | 13.24 / 19.20 / 23.46 | 5.95 | none | 1.02 | 1.07 | 59.9 |
| 4K60 paced | ab3 | 4 | 2702 | 17.63 / 24.27 / 28.95 | 5.70 | 2.15 | 6.07 | 8.21 | 60.0 |
| | | off | 2685 | 18.11 / 24.63 / 27.30 | 5.86 | none | 7.53 | 6.38 | 60.1 |
| 4K60 | ab4 | 4 | 2702 | 11.27 / 17.79 / 18.97 | 5.68 | 2.04 | 0.06 | 2.19 | 60.3 |
| | | off | 2703 | 12.51 / 18.89 / 20.19 | 5.90 | none | 1.01 | 1.01 | 60.3 |
| 4K60 | ab5 | 4 | 2689 | 11.39 / 17.76 / 19.04 | 5.70 | 2.03 | 0.07 | 2.19 | 60.3 |
| | | off | 2697 | 12.72 / 19.06 / 20.41 | 5.88 | none | 1.02 | 1.00 | 60.2 |

**This branch's own build.** A release `butterpollo.exe` built from the branch (with the mode switch fix below) in the 3.1.1 package, 4K60 loopback, default settings against `video_slice_delivery = off`, with the installed host's app closed and e2e's full checks (both passed). The host log said `video slice delivery slice_blocks=4` for the default and `0` for off. Other sessions' builds kept the CPU at 59 to 66%; no game ran.

| Case | Pair | Arm | Frames | end_to_end median / p95 / p99 (ms) | encode median | overlap median | send median | assemble median | fps |
| --- | --- | --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 4K60 | ab6 | default (`auto`) | 2654 | 11.62 / 17.80 / 19.26 | 5.74 | 1.99 | 0.07 | 2.16 | 60.2 |
| | | off | 2702 | 12.80 / 19.14 / 21.09 | 5.95 | none | 1.03 | 1.03 | 60.2 |

**Gain (off minus 4, median `end_to_end`):** 4K60 1.17, 1.33, 1.24, 1.33 and (branch build) 1.18 ms over the five pairs; under the game its p99 was 5.0 and 9.6 ms worse (decode p99 spikes of 17.5 and 23.6 ms in the sliced runs), without it p95 and p99 were 1.1 to 1.8 ms better in all three pairs. 4K60 paced 0.99 and 0.48 ms (p95 1.97 and 0.36 ms better, p99 4.58 better and 1.65 worse). 1440p120 0.32 ms (p99 0.86 ms worse), 1440p120 paced -0.10 ms (tails better), 1080p60 0.30 ms (p95 1.0 and p99 6.1 ms worse, with a decode p99 spike in that run).

**Why the emulation and the phone gained little.**

- **The gain is the encoder's slice lead, and the lead grows with the picture.** `overlap`, the time the first block is on the wire before the encoder finishes, was 1.8 to 2.1 ms at 4K, 0.8 to 0.9 ms at 1440p and 0.5 ms at 1080p (0.93 ms on the phone's 1080p stream on October 23). Against that the receiver puts four blocks together instead of one: `assemble` grows by 0.5 to 0.9 ms here and by 0.5 ms on the phone. At 4K the lead clears that cost by about 1 ms; at 1440p and 1080p it does not, and the tails get no better. The phone's 0.17 ms on October 23 is this, not a client that cannot use slices: Nightjar and stock Moonlight reassemble the blocks and decode the whole frame either way (no client decodes H.264 or HEVC slices early; Nightjar's early decode is PyroWave's).
- **Pacing stretches the wire time past the lead.** At 160 Mbps a 4K frame of this content needs 7.6 ms on the wire, 3.6 times the 2.1 ms lead. The sender starts 2.1 ms early but finishes only 1.5 ms early (`send` 7.57 to 6.11 ms), because between blocks it waits for the next slices, and the picture is complete about 1.0 ms sooner (October 23: 0.5 to 1.0 ms). It is still a gain, with better p95 and p99, so `auto` does not look at `clientWireless` or the pace. At 1440p120 the 0.9 ms lead is lost entirely to the wait and the extra reassembly.
- **Loss played no part.** No run injected loss and the receiver decoded every frame it got; October 23's 1% loss runs showed no difference and only 5% loss cost recoverability (smaller blocks). 
- **The game's load hits the sliced loopback arms.** With the user's game running, the sliced 4K60 and 1080p60 loopback runs received 1.2 to 1.7 fps fewer and carried decode p99 spikes (17.5 and 23.6 ms at 4K) that their whole-frame pairs and the paced sliced runs did not show; the paced cases received 0.5 and 2.1 fps more with 4. With less load (`ab4`, `ab5`) both arms held 60.3 fps and every percentile was better with 4. The receiver decoding 4K with D3D11VA on the GPU the game uses is the likely cause; it was not isolated further.

**Scene cuts.** `bottleneck.py --codec hevc --mode 3840x2160x60 --bitrate 80000 --seconds 30 --cut-ms 2000 --rfi --hw-decoder d3d11va` (a full-picture cut every 2 s, pictures timed from capture to decode): picture age median / p95 / p99 was 16.53 / 18.35 / 22.44 ms off and 15.11 / 17.35 / 18.73 ms with 4, paced 20.54 / 22.83 / 25.78 against 20.98 / 22.36 / 23.29. The cut frames came to about 420 KB, under the frame cap: no overflow, slice delivery stayed on throughout.

**Moonlight's host processing reading rises.** The frame header's value (`host_mean_ms`) went from 0.63 to 2.91 ms at 4K60 and from 0.68 to 2.51 ms paced (1440p120: 0.49 to 1.51), as on October 23: a client's overlay shows about 2 ms more host processing on these streams while the picture arrives about 1 ms sooner. The value's definition is unchanged.

**Rule kept.** `auto` gives four blocks when the stream's picture has at least 6.2 million pixels (three quarters of 4K) and off below, from the negotiated width and height; it also stays off when the stream would use intra refresh the client asked for, so a client that wants refresh stripes keeps them (an explicit `2` or `4` still trades them for keyframe recovery). Explicit `off`, `2` and `4` override it; WebRTC stays off. A mid-stream size change (0x5532) rebuilds the encoder, which decides again; the send path now takes the rebuilt encoder's count (before, it kept the session start's, so 1440p switched to 4K sliced in the encoder, without intra refresh or the oversize-cut re-encode, while the host joined every frame; 4K switched to 1440p was harmless). Each frame carries its count to the sender thread, so an open frame ends as it began; unit tests cover both directions and the overflow latch. No client or protocol change. The step between 1440p and 4K is where the lead clears the reassembly cost on every 4K case measured (loopback here and on October 23, real Wi-Fi to the laptop on October 23, paced); there are no measurements between 3.7 and 8.3 million pixels.

**Not measured.** The laptop over real Wi-Fi was not rerun (its Nightjar was busy with another test session; October 23's run gave 1.41 ms at 4K60, before the `clientWireless` hint paced it); a 4K stream to a phone; H.264 (October 23: same as HEVC); game content, and scene cuts at bitrates high enough to push a cut frame past the frame cap (slice delivery turns off the oversize-cut keyframe re-encode, so such a cut still turns slice delivery off for the stream with a warning, as before); a mid-stream mode switch on hardware (the e2e receiver cannot ask for one; unit tests only); paced and 1440p with the branch build (the earlier arms ran the 3.1.1 package with `off` against `4`, the code `auto` selects). Raw runs: `C:\src\butterpollo-release\slice-cap\ab1`, `ab3`, `ab4`, `ab5`, `ab6` and `cuts`.

## November 1: client error correction on real Wi-Fi (Retroid)

The phone run the October 27 decision waited for: Nightjar's Error correction "Host" (the PC's adaptive FEC, starting at 20 %) against "Automatic" (`rlFecPercentage=auto`, statistical FEC from the client's 0x5539 reports) on the Retroid Pocket 6 over the home Wi-Fi. Harness `tools/hw/fec_wifi_ab.py` (catalog case `net-fec-auto-retroid`): Nightjar Android 4.1.0 (a debug build, `com.butterpollo.client.njrf`), an isolated 3.1.0 host on 192.168.1.20:48463 with RUST_LOG debug, RX 7900 XT, HEVC 1080p60 with HDR off, 60 s per run, three runs per arm at 40 Mbps and three at 150 Mbps, run in the order H A A H A H at 40 Mbps and then H A A H H A at 150, one run at a time under GPU-LOCK and RETROID-LOCK. The test-owned motion probe (`motion_probe.rs`, noise above a timestamp strip) keeps the encoder at its bitrate cap; a plain desktop sent 4.5 Mbit/s at 40 Mbps and lost nothing. The link stayed at Wi-Fi 7, 5 GHz channel 128 and -43 to -46 dBm, with the device left in one place. Link speed, read before each run and at its middle, was 960-1441 Mbit/s, except two readings of 288 (both in Automatic runs, neither at one of its losses). The host log confirmed each arm (`client fec choice ... choice=auto`, every report `used=true`; no choice line and `rlFecPercentage=host` for Host). Lost % and unrecovered blocks are the client's own 0x5539 reports, which Nightjar sends under both arms. Frames lost are gaps in Nightjar's frame log, freezes are displayed-frame gaps over 100 ms after the first 5 s, IDR requests and host processing (`host_mean_ms`, mean of the 5 s lines) are from the host's "stream timings", and the first IDR of every stream counts as 1.

| Arm | Lost % (3 runs) | Unrecovered blocks | Frames lost | IDR requests | Freezes | Host ms | Sent Mbit/s | Receive to present p50 / p95 ms |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 40 Mbps, Host | 0 / 0.001 / 0 | 0 / 0 / 0 | 0 / 0 / 0 | 1 / 1 / 1 | 0 / 0 / 0 | 0.55 / 0.51 / 0.58 | 38.2-38.5 | 15.2-16.5 / 20.4-22.5 |
| 40 Mbps, Automatic | 0 / 0.029 / 0 | 0 / 1 / 0 | 0 / 3 / 1 | 1 / 2 / 2 | 0 / 0 / 0 | 0.58 / 0.59 / 0.55 | 31.7 | 14.7-15.9 / 19.3-20.2 |
| 150 Mbps, Host | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 | 1 / 1 / 1 | 0 / 0 / 0 | 0.62 / 0.56 / 0.64 | 146.9-147.1 | 17.8-20.0 / 21.9-26.2 |
| 150 Mbps, Automatic | 0 / 0.066 / 0 | 0 / 5 / 0 | 1 / 8 / 1 | 2 / 3 / 2 | 0 / 0 / 0 | 0.68 / 0.73 / 0.60 | 112.9-122.1 | 17.6-20.9 / 21.4-31.7 |

Automatic measured worse. A second after the stream starts, statistical FEC sees no loss and drops parity from 20 to 0 %. From then on any lost packet costs a frame: five of the six Automatic runs lost frames and asked for a keyframe (6 extra IDR requests, 14 frames, 6 unrecovered blocks), against none in the six Host runs. Host lost 0.001 % in one run, and its 20 % parity recovered all of it. The worst Automatic run had a 383-packet burst in one second while parity was 0.4 %: 5 blocks were lost, LinkRate stepped the bitrate down (119 → 59 Mbps, back to 90 by the end of the run), and receive-to-present p95 rose to 31.7 ms. In three Automatic runs a single frame went missing while the reports said `missing=0`. Nothing was lost there: one packet arrived after its successor, and in a block with no parity Nightjar's speculative lost-frame report fired at once, so the frame was dropped and the host answered with a keyframe (`reference invalidation answered with a keyframe` in the same second as the clean report). None of the losses froze the picture (the keyframe came within about 3 frames), and host processing stayed within 0.03 ms (40 Mbps) and 0.06 ms (150 Mbps) of Host. Automatic sent 17-23 % less, because it sent no parity.

Decision: Host stays the default error correction on Android and desktop. Automatic stays an option. On a clean link it is worse on unrecoverable frames and IDR requests, the opposite of the shaped NUC links on October 27, where loss was constant and the estimator had something to see. Before it is measured again, statistical FEC needs a parity floor, and Nightjar must stop treating a late packet in a block without parity as a lost frame.

Both fixes, then the 150 Mbps rerun. Statistical FEC now keeps at least 10 % parity (`MINIMUM_PERCENT` in `rust/core/src/statistical_fec.rs`): half of the PC's 20 %, which recovered everything this link lost, and still 18 shards per 1080p60 block at 150 Mbps. The highest loss-free percent stays the cap. Nightjar's queue (`client/protocol/client/src/video/queue.rs`, shared by Android and desktop) no longer sends the speculative lost-frame report from a block without parity, because there it can't tell a late packet from a lost one. A packet that never comes is still reported when the next frame starts. With the floor every block carries parity, so the rerun exercised only the floor. It used the same Nightjar build, a host built from the fix branch in nj-e2e-host, and the same harness and setup. There were two runs per arm in the order H A A H, at 150 Mbps only. The link was at -44 to -47 dBm, 960-1441 Mbit/s (one reading of 432 before an Automatic run). The host log shows Automatic going from 20 to 10 % a second in and staying there One run went back to 20 % for 10 s after a 0x5539 report went missing on the way, which is the designed fallback after a report gap.

| Arm (150 Mbps) | Lost % (2 runs) | Unrecovered blocks | Frames lost | IDR requests | Freezes | Host ms | Sent Mbit/s | Receive to present p50 / p95 ms |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Host | 0 / 0 | 0 / 0 | 0 / 0 | 1 / 1 | 0 / 0 | 0.54 / 0.57 | 147.0 | 18.2-18.5 / 22.9-25.7 |
| Automatic, 10 % floor | 0 / 0 | 0 / 0 | 0 / 0 | 1 / 1 | 0 / 0 | 0.75 / 0.71 | 121.4-122.0 | 17.7-18.3 / 21.3-26.8 |

Automatic with the floor matched Host on everything the decision counts: no loss, unrecovered blocks, lost frames or extra IDR requests, and no freezes in any of the four runs. Host processing was 0.18 ms higher on average, as in the first batch (0.21 ms at worst, inside the 0.3 ms limit). Both arms encoded at 119 Mbps, and Automatic sent 17 % less (10 % parity instead of 20 %). This link lost nothing in these four minutes, so the floor was never tested against a burst like the 383 packets of the first batch. At 10 % it recovers up to 18 shards per block, where 0.4 % recovered none. On this clean link Automatic was equal to Host. That alone doesn't decide the default.

Under shaped loss, with the same host build: catalog case `net-fec-auto-nuc` (`linkspeed.py`, nightjar-cli in the NUC container, image unchanged), wifi (150 Mbit/s, 3 ± 2 ms, 0.5 % loss, 20 Mbps) and wifi-hi (60 Mbps), two 45 s runs per arm, Host first. Picture age is end-to-end, from linkspeed's clock sync. The session wasn't elevated, so the runs used nj-e2e-host, whose exe already has inbound rules, instead of linkspeed's own firewall rule.

| Arm | Frames lost % (2 runs) | Unrecoverable frames | IDR requests | Freezes | Picture age p50 / p99 ms | Host ms | Sent Mbit/s |
| --- | --- | --- | --- | --- | --- | --- | --- |
| wifi, Host | 0 / 0 | 0 / 0 | 1 / 1 | 0 / 0 | 17.8, 17.6 / 31.3, 31.2 | 0.66 / 0.67 | 18.8-18.9 |
| wifi, Automatic | 0.14 / 0 | 2 / 8 | 4 / 2 | 0 / 0 | 17.3, 17.8 / 30.0, 26.9 | 0.63 / 0.57 | 15.4-15.9 |
| wifi-hi, Host | 0 / 0 | 0 / 0 | 1 / 1 | 0 / 0 | 18.1, 18.0 / 31.4, 31.5 | 0.63 / 0.64 | 23.6-24.1 |
| wifi-hi, Automatic | 0.22 / 0 | 2 / 0 | 4 / 1 | 1 / 0 | 18.3, 18.1 / 31.0, 30.2 | 0.66 / 0.63 | 32.1-32.9 |

Automatic measured worse under loss. `linkspeed.py compare` fails both profiles on loss (0.07 and 0.11 % against 0). Across the four runs Automatic had 12 unrecoverable frames to Host's 0, 7 extra IDR requests to none, and one 129 ms freeze. Picture age was within 0.15 ms at p50 and lower at p99 (-2.8 and -0.9 ms). The floor plays no part here. Statistical FEC goes from 20 to 37-50 % (its cap) within two seconds and stays there, while Host keeps its 20 %. Even so, Automatic lost frames in the first second, before any report (at the same 20 % as Host), and later at 50 %. The jitter reorders far more packets than netem drops: the client's FEC status counts 15-47 thousand missing packets per run in both arms. Why Automatic loses frames that Host's lower parity recovers is open. It did not converge in this session's timebox.

Host processing: the +0.18 ms on the Retroid doesn't come from statistical FEC's work. Timed in a release build of `butterpollo-core`, the per-frame calls cost 0.08 µs under Automatic (0.005 µs under Host), and the search for the largest whole recovery frame, run once a second, costs 2.7 µs. On the NUC, Automatic's host processing averaged 0.02 ms lower than Host's (0.63 against 0.65 ms). On the Retroid, the 5 s medians fall into two states, about 0.5 and about 0.7 ms. Host runs settle at 0.5 after the first 5-25 s; Automatic runs, which send 17 % fewer packets, stayed at 0.7. In the first batch one Host run also spent its first 25 s at 0.75 with no stream event at the change. So this is a property of the PC, not of the FEC code, and nothing in the FEC code removes it.

Decision: Host stays the default error correction. Automatic now matches it on a clean Wi-Fi link, but it is worse under loss, and that is the condition error correction exists for.

## Initial measurement environment

Measured locally on 2026-10-01: Ryzen 7 5800X3D (8 cores/16 threads), RX 7900 XT, AMD driver 32.0.31041.1004, Windows x64, Rust 1.98.1 release builds. The initial HEVC/AV1 runs captured a 1968×2184 HDR desktop. The later 2.0 candidate runs captured a 2560×1440 SDR desktop and converted/scaled it to the requested format; physical HDR remained disabled. Neither source establishes native 4K capture performance. Hosts ran on loopback with isolated configurations and display changes disabled. The installed production service was preserved; it was stopped during the 2.0 candidate tests.

The measured reason to switch is video FEC generation: the Rust implementation
is 1.26–1.40× faster than the original C++ implementation on representative
video blocks, using 21–29% less CPU time for identical parity bytes.
GPU-resident HDR processing, bounded texture/encoder queues and a Rust-rendered
console are additional implementation benefits.

## Reproduce on another machine

The release ZIP includes `butterpollo-performance.exe`, which captures one frame and prints JSON. It does not start a service or change display configuration. A functioning local display/capture session and the relevant codec/GPU driver are required.

```powershell
.\butterpollo-performance.exe --encoder amf --codec hevc --hdr --width 3840 --height 2160 --fps 120 --bitrate 80000 --seconds 8
.\butterpollo-performance.exe --encoder amf --codec hevc --hdr --width 3840 --height 2160 --fps 120 --bitrate 80000 --seconds 8 --paced
.\butterpollo-performance.exe --encoder amf --codec hevc --hdr --width 3840 --height 2160 --fps 120 --bitrate 80000 --seconds 8 --cpu
```

Unpaced mode measures capacity with a bounded queue; paced mode measures completed-output latency at the requested cadence. `--cpu` reads back the captured frame once and measures the CPU compatibility encoding path. JSON reports source dimensions, adapter, returned-frame count, call time and submission-to-observed-output time. The source probe is `probes/src/performance.rs`; `cargo build -p butterpollo-probes --bin butterpollo-performance --release --locked` builds it with the SDK environment from the main build.

For full streams, use an isolated host configured with base port 48123, the fixture credentials `test` / `rust-smoke-only` and a Desktop app. These are test-only credentials for a loopback fixture. `tests/build-moonlight-client.ps1` builds the independent C client against the initialized Moonlight-common-c submodule. The MSYS2 UCRT64 environment additionally needs FFmpeg decoding development libraries and OpenSSL (`mingw-w64-ucrt-x86_64-ffmpeg` and `mingw-w64-ucrt-x86_64-openssl`), alongside Opus, CMake, Ninja and GCC. Python needs `requests` and `cryptography`. The probe creates a client certificate, performs real PIN pairing, grants only its fixture launch permissions and cancels/unpairs that fixture afterward.

```powershell
$env:BUTTERPOLLO_TEST_PORT = '48123'
.\rust\tests\build-moonlight-client.ps1 -ArtifactDirectory C:\path\to\artifacts
python rust/tests/interop.py C:\path\to\artifacts hevc-hdr 1920 1080 120 20 20000 1
python rust/tests/interop.py C:\path\to\artifacts hevc-hdr 3840 2160 120 20 80000 4
python rust/tests/interop.py C:\path\to\artifacts av1-hdr 3840 2160 120 20 80000 4
```

The positional arguments after the artifact directory are codec, width, height, requested fps, duration, requested bitrate in kbps and software decoder thread count. Reports contain per-half-second host counters and the derived host steady rate. Requested Moonlight bitrates can be adjusted during negotiation; the actual encoder bitrate is in each session sample.

## November 13: virtual mouse against injection

Measured with the probe in [Virtual mouse and touchpad](../docs/virtual-mouse.md#measuring-it) on an RX 7900 XT PC: three virtual-mouse and three injection legs, alternating, with a 250 Hz stream of moves. From a move reaching the host's injector to the game's `WM_INPUT`, the virtual mouse took about 0.25 ms at p50 (246-253 µs) against injection's 0.19 ms (189-190 µs), and about the same at p95 (4641-4662 µs against 4630-4638 µs). Automatic stays the default: the 0.06 ms costs less than input a game ignores or flags. (Moved here from the virtual mouse guide on 2026-11-17.)

## November 12: Frame Warp

How much of a camera turn's input-to-picture delay [Frame Warp](../docs/frame-warp.md) takes off
the screen, and what it costs the host. Loopback on the RX 7900 XT: `look_probe` (a fake
mouse-look game, 1 picture px per mouse count, 50 ms game lag, drawn at 120 Hz) on the primary
display at 2560x1440, an isolated packaged host, nightjar-cli receiving H.264 at 60 fps and
40 Mbps with the scripted turn pattern (seed 7), 60 s per run. `rust/release/frame_warp_accuracy.py`
joins the client's shift log to the probe by barcode. "Without" is how far each shown picture
is from where the client's input says it should be; "with" is what is left after the shift.

Two runs of the release build:

| Measure | Run 1 | Run 2 |
|---|---|---|
| Model locked, after the first picture | 0.62 s | 0.62 s |
| Pictures with a locked model | 98.9% (3,545 of 3,585) | 98.9% (3,543 of 3,583) |
| Learned gain x, y (true -1.0) | -0.986, -0.980 | -0.994, -0.994 |
| Learned lag (the game's 50 ms plus draw to capture) | 64 ms | 60 ms |
| Models sent after the first | 5 | 6 |
| Displacement without Frame Warp | median 64.9 px, p95 184.2 px | median 64.9 px, p95 184.2 px |
| Left with Frame Warp | median 2.2 px, p95 13.4 px | median 1.4 px, p95 10.6 px |
| Removed | 95.8% | 96.4% |

How the calibrator got here, on this rig. The vertical gain went from -0.33 to -0.90 over three
estimator changes: the HUD found so far is left out of the motion measurement (its static bars
pulled vertical shifts toward zero), shifts are refined to a tenth of a pixel (a three-point
parabola rounded slow turns toward whole pixels), and a picture counts as still when most of its
textured cells are unchanged. That build removed 90.4% (median 5.1 px, p95 29.8 px left), but it
replaced the model with every fit that explained more: 89 models in 60 s, the lag wandering
between 52 and 62 ms, each change moving every frame's tag. Keeping a locked model unless a
fresh fit explains 3 points more froze the lag picked at the first lock, 0.6 s in: one model,
86.2% and 88.6% removed over two runs, since at a 99% fit no fit can explain 3 points more. The
rule now is 3 points or a quarter of what the locked model leaves unexplained, whichever is less,
and a kept model takes the least-squares gain at its lag, which settles as turns add up.

GPU cost of the thumbnail and HUD passes (ignored test `the_passes_finish_within_a_frame` in
`rust/windows/src/compute_frame_warp_tests.rs`, 300 iterations, submit to completion, an upper
bound since it includes the queue):

| Capture | Median | p95 |
|---|---|---|
| 1920x1080 | 0.15 ms | 0.25 ms |
| 2560x1440 | 0.14 ms | 0.17 ms |
| 3840x2160 | 0.16 ms | 0.20 ms |

The HUD pass now runs only on captures it compares (the scene has moved a thumbnail pixel since
its reference), so most captures while turning slowly cost the thumbnail alone.

Host processing, the same stream with Frame Warp on and off, medians of the ten 5 s stream
timings windows after the first:

| | Host mean | Host p99 | Present to send mean | Encode mean | Convert |
|---|---|---|---|---|---|
| Off | 0.65 ms | 0.83 ms | 3.58 ms | 3.11 ms | 0.18 ms |
| On, run 1 | 0.56 ms | 1.07 ms | 3.61 ms | 3.03 ms | 0.24 ms |
| On, run 2 | 0.54 ms | 1.03 ms | 3.59 ms | 3.05 ms | 0.25 ms |

Present to send is the same within 0.03 ms; the passes add about 0.07 ms to the conversion stage
and 0.2 ms to the host p99, while the host mean moved by more than that between runs either way.
The host does no Frame Warp work for a client that has not asked.

A real game, with the first build: Assassin's Creed Black Flag Resynced on the same rig, sailing in a storm (a
third-person camera orbiting the ship, sea and ship moving on their own, the game near 168 fps),
the same scripted turns for 60 s. The model locked 0.63 s after the first picture and held on
91.8% of pictures (3,289 of 3,583), with a learned lag of 88 to 108 ms (median 90 ms) and a fit
of 0.80 to 0.93. It relearned twice: the gain went from -0.90 to -0.55/-0.21 and then -0.44 as
the orbiting camera's response changed with its angle. The median shift while turning was 70 px
(p95 213 px). Without the probe's barcode the remaining error can't be measured on a game.

The same game streamed to real clients over the network from an isolated host on this PC, the
turns swiped or moved by script, mid-turn screenshots taken on the client:

- Retroid Pocket 6 (Nightjar for Android, Vulkan, 1920x1080). Fitting each axis on its own, the
  vertical gain followed the slight vertical drift of sideways swipes, mostly the ship's roll,
  and the model was resent about every 200 ms. An axis with under a quarter of the other's input
  now takes the other's gain. In the last run (50 s of swipes) the lag changed once (110 to
  88 ms) and the gain followed the orbiting camera's changing response, from -0.37 to -0.22 px per
  count in steps of 2 to 5%, about twice a second while turning, at a fit of 0.89 to 0.93. The HUD
  pass at first missed slow turns and translucent pieces: it now compares captures far enough
  apart for the scene to have moved a thumbnail pixel, keeps edges that hold their shape, and
  joins pieces. Quest text, compass, objective marker and the icon wheel stayed in place in 8 of
  8 mid-turn screenshots. The thin three-segment bar held over the dark deck (small tears in 2 or
  3 of 6) but tore along its top edge over white water in most screenshots of the last run.
- Radeon 780M laptop (Nightjar for Windows, 2880x1800). The 2560x1440 capture is letterboxed
  into that stream; the HUD mask had been laid over the whole stream, up to 80 px off, and the
  HUD showed twice. Placed where the capture shows, with the bars counted as HUD, it stayed single
  in every screenshot. Locked at -0.46 px per count, fit 0.81. Small pieces that change in play,
  the wheel's selection bracket and the end of a bar, still ghost when the picture shifts.

Not measured here: NVIDIA (no hardware) and receivers other than nightjar-cli.

## November 12: Frame Warp lens

What Frame Warp leaves away from the picture's centre, and what the
[lens](../docs/frame-warp.md) takes off it. The rig is the one above, with two changes:
`look_probe --fov DEGREES` draws its world through a perspective camera of that horizontal field
of view (at 90 degrees a turn left or right moves the picture's left and right edge twice as far
as its centre), and `frame_warp_accuracy.py` compares 49 points (a 7 by 7 grid) of every
shown picture with where the turned camera shows them. "Centre" is the middle point, "whole
picture" the mean over all 49 and "edge" the mean over the outer ring of 24, per picture. The 4.0.0 host is the released package; its client
is the nightjar-cli built with it. One 60 s run each, seed 7, 2560x1440, H.264 at 60 fps.

At 90 degrees:

| Measure | 4.0.0 host, 5.0 client | This build, host and client | This host, 5.0 client |
|---|---|---|---|
| Learned gain x, y (true -1.0 at the centre) | -1.173, -1.172 | -0.988, -0.984 | -0.995, -0.995 |
| Learned field of view | none | 88.9 degrees (96.7% of locked pictures with a lens) | not sent |
| Model locked, after the first picture | 0.60 s | 0.63 s | 0.62 s |
| Centre: without Frame Warp | median 66.8 px, p95 194.4 px | median 67.7 px, p95 195.5 px | median 66.1 px, p95 193.7 px |
| Centre: left with Frame Warp | median 10.7 px, p95 38.8 px | median 2.2 px, p95 12.4 px | median 1.9 px, p95 11.6 px |
| Centre: removed | 84.2% | 96.0% | 96.2% |
| Whole picture: without Frame Warp | median 91.6 px, p95 269.4 px | median 91.9 px, p95 270.7 px | median 90.0 px, p95 268.5 px |
| Whole picture: left with Frame Warp | median 23.9 px, p95 73.9 px | median 8.0 px, p95 27.4 px | median 29.7 px, p95 91.5 px |
| Whole picture: removed | 73.6% | 91.8% | 67.9% |
| Edge: without Frame Warp | median 104.2 px, p95 309.3 px | median 105.0 px, p95 310.7 px | median 102.7 px, p95 308.2 px |
| Edge: left with Frame Warp | median 36.5 px, p95 112.3 px | median 10.2 px, p95 35.7 px | median 43.1 px, p95 133.7 px |
| Edge: removed | 65.4% | 90.8% | 58.5% |

4.0.0 slides the whole picture by one shift, and takes its gain from the median cell of a
picture that moves more toward its edge: 17% too long at the centre, still too short at the
edge. A client that draws the lens gets the centre's gain and the field of view, and the edge is
as right as the centre was. Nightjar 5.0 with this host is the trade in the last column: the
host sends it the centre's gain too, so its centre goes from 84.2 to 96.2%, and the edge, which
4.0.0's longer gain happened to serve, from 65.4 to 58.5%.

Other fields of view and a flat picture (the probe without `--fov`), this build on both sides:

| Measure | 70 degrees | 90 degrees | 110 degrees | Flat picture |
|---|---|---|---|---|
| Learned gain x, y (true -1.0) | -1.001, -1.001 | -0.988, -0.984 | -0.984, -0.984 | -0.996, -0.996 |
| Learned field of view | 67.8 degrees | 88.9 degrees | 107.6 degrees | none |
| Centre: left with Frame Warp | median 2.0 px, p95 12.6 px | median 2.2 px, p95 12.4 px | median 2.6 px, p95 13.3 px | median 1.1 px, p95 10.7 px |
| Centre: removed | 95.8% | 96.0% | 95.6% | 96.4% |
| Whole picture: without Frame Warp | median 78.6 px, p95 228.3 px | median 91.9 px, p95 270.7 px | median 116.1 px, p95 362.6 px | - |
| Whole picture: left with Frame Warp | median 4.9 px, p95 17.0 px | median 8.0 px, p95 27.4 px | median 15.4 px, p95 55.4 px | - |
| Whole picture: removed | 93.7% | 91.8% | 87.5% | - |
| Edge: without Frame Warp | median 84.9 px, p95 246.8 px | median 105.0 px, p95 310.7 px | median 142.7 px, p95 454.1 px | - |
| Edge: left with Frame Warp | median 6.1 px, p95 20.6 px | median 10.2 px, p95 35.7 px | median 20.5 px, p95 75.2 px | - |
| Edge: removed | 93.0% | 90.8% | 86.3% | - |

The flat picture gets no lens and the result it had before (95.8 and 96.4% above). A first run
at 110 degrees is left out: another build on this PC ran during it, the input-to-picture gap's
p95 went from about 190 to 434 px between its 20th and 50th second, and the repeat without that
load is the one in the table.

How the field of view settles, from the models the client logged. At 90 degrees: no lens until
2.6 s (the first lock, 0.63 s in, is 4.0.0's flat model with a gain of -1.14), then 82.6 degrees,
85.2 at 4.0 s, 87.4 at 5.9 s, 88.9 from 7.2 s to 54.8 s and 86.6 for the last five seconds. At
70: 64.6 at 2.5 s, 67.8 at 5.9 s, 69.3 from 35 s. At 110: 107.6 at 1.2 s, kept to the end.

How the estimate got here, on the 90 degree picture. The first build read 78 degrees: it fitted
each cell's shift at the cell's centre, and a profile measures where its slopes are, which in a
picture stretched toward its edge is nearer the middle. Counting each shift where it was
measured read 84 and 70 by turns. What pulled it down was the probe's HUD: the mask the client
holds still covered the ammo box alone, and the minimap, the health bar and the barcode stayed
in the profiles of the corner cells, holding back the shifts a lens is read from. Leaving out
every pixel that stays put while its surroundings move, and taking the moving average out of
each picture line so rows half under a HUD leave no step, read 86; capping what one cell can
cost a field of view, and estimating between the 2 degree steps, 88.9.

What is left at the edge of the 90 degree run (median 10.2 px), recomputed from its log: with
the true 90 degrees in place of the learned values, 8.6 px; with the ideal centre shift as well,
6.4 px; and with the camera level besides, 0.15 px. The 6.4 px is the roll a turn left or right
puts into a picture that looks up or down (the probe's camera was pitched by a median of 6.8
degrees, p95 11.0), which the lens does not draw.

Cost on the host. The motion measurement runs on Frame Warp's worker thread, off the frame's
path. `Measurer` alone over the 1,790 thumbnails one 60 s run captured (release build, five
passes each, no build running): 0.47 ms median and 0.50 ms p95 per compared capture with
4.0.2's code, 1.57 ms and 1.65 ms with this build's per-line profiles and still pixels. Present
to send, the median of the ten 5 s stream timing windows after the first: 3.54 ms on 4.0.0 at 90
degrees; on this build 3.48 ms (70 degrees), 3.61 ms (flat), 3.63 ms (110 degrees) and, in the
two 90 degree runs, 4.20 and 3.88 ms with the encode at 3.74 and 3.38 ms where every other run
of either build reads 2.98 to 3.12 ms. Those two ran minutes before the same build's other runs
while other sessions used this PC. Repeated on November 13 on the idle PC, the 4.0.0 package and
this build in turn at 90 degrees, 60 s a run, the mean of the ten windows: present to send 3.56
and 3.54 ms on 4.0.0 against 3.57 and 3.55 ms on this build (p99 4.01 and 3.86 against 3.97 and
3.93 ms), the encode 3.07 and 3.05 against 3.07 and 3.06 ms. The longer measurement costs a
frame nothing these runs can show.


## December 25: late pictures at 120 fps under load

`gaming-pc` (Radeon RX 7900 XT, 1080p monitor, the graphics card full), 25 s a run, old and new pacing in
pairs, commit 5c14002075 against the 8.1.3 build before it. A picture is late when more than 1.5 periods lie
between it and the one before, counted on the host. The wait is from the finished picture to its sending.

| Pair | Late, old and new | Pictures a second, old and new | Wait, average | Wait, p95 |
| --- | --- | --- | --- | --- |
| 120 fps, 1 | 57, 79 | 119.04, 119.12 | 0.08, 0.07 ms | 0.08, 0.10 ms |
| 120 fps, 2 | 88, 0 | 119.03, 119.99 | 0.08, 0.05 ms | 0.13, 0.10 ms |
| 120 fps, 3 | 49, 24 | 120.00, 120.09 | 0.06, 0.06 ms | 0.12, 0.12 ms |
| 120 fps, 4 | 3, 0 | 120.02, 120.01 | 0.05, 0.11 ms | 0.11, 0.10 ms |
| 60 fps, 1 | 0, 0 | 60.00, 60.00 | 0.04, 0.05 ms | 0.04, 0.12 ms |
| 60 fps, 2 | 0, 0 | 60.00, 60.00 | 0.04, 0.04 ms | 0.08, 0.04 ms |

In all 197 late pictures became 103. In pair 1 the source had no picture for 72 of the 79. The runs differ too
much for four pairs to prove the size of the gain; the same eight recordings played through both versions give
470 and 283, none worse. When Windows hands over every third picture about 6 ms late, a replay shows a wait
of 0.5 to 1.5 ms, at worst 3; these runs had no such stretch.

## Linux host

See the [Linux checks](../docs/linux.md#verification) for the current host and
[the original port’s measurements](https://github.com/RamazanKara/Rubylight/blob/4ec237568a411c61211a59c32fae2c063c7a0663/BENCHMARKS.md)
for Joar Fogler’s results on a GeForce RTX 4080 SUPER.

## Hardware covered

Measurements ran with AMD AMF on an RX 7900 XT host, with real-client Wi-Fi
runs to a Radeon 780M laptop recorded for
[2.2.9 on October 12](PERFORMANCE_WORK.md#real-wi-fi-hardware-receiver-streams-october-12)
and [rc.24 on October 8](PERFORMANCE_WORK.md#october-8-real-client-picture-age-over-wi-fi-rc24-laptop).
Native NVENC calls the installed NVIDIA driver directly and supports reviewed
API versions 11.0–13.0, reference frame invalidation, D3D11 4:2:0/8-bit 4:4:4
and GPU-only CUDA interop for ten-bit 4:4:4. QSV has native D3D11 imports, and
TrueHDR has a shared-device GPU path. PyroWave uses shared D3D11/Vulkan planar
GPU inputs and reads back only the encoded bitstream. Unsupported native
formats and software encoding use CPU compatibility paths. The GPU texture
pools and native encoder queues are bounded to eight retained frames.
[Features](../docs/features.md) lists everything the host does.

## Measurements from October 2026

The older records are on [a page of their own](performance/2026-10.md), with their text unchanged.

- <a id="october-30-a-focused-games-pictures-beside-another-window"></a>[October 30: a focused game's pictures beside another window](performance/2026-10.md#october-30-a-focused-games-pictures-beside-another-window)
- <a id="october-29-nightjar-desktop-on-a-vrr-panel-and-a-fixed-one"></a>[October 29: Nightjar desktop on a VRR panel and a fixed one](performance/2026-10.md#october-29-nightjar-desktop-on-a-vrr-panel-and-a-fixed-one)
- <a id="october-29-false-slow-pace-latches-and-a-stalled-adapter-rc4-field-logs"></a>[October 29: false slow-pace latches and a stalled adapter (rc.4 field logs)](performance/2026-10.md#october-29-false-slow-pace-latches-and-a-stalled-adapter-rc4-field-logs)
- <a id="october-28-the-consoles-stream-page-against-the-browser-page-d4"></a>[October 28: the console's Stream page against the browser page (D4)](performance/2026-10.md#october-28-the-consoles-stream-page-against-the-browser-page-d4)
- <a id="october-28-oversize-scene-cuts-encoded-again-as-keyframes"></a>[October 28: oversize scene cuts encoded again as keyframes](performance/2026-10.md#october-28-oversize-scene-cuts-encoded-again-as-keyframes)
- <a id="october-28-lost-scene-cuts-and-recovery-keyframes-past-four-fec-blocks"></a>[October 28: lost scene cuts and recovery keyframes past four FEC blocks](performance/2026-10.md#october-28-lost-scene-cuts-and-recovery-keyframes-past-four-fec-blocks)
- <a id="october-27-audio-passthrough-encode-cost"></a>[October 27: audio passthrough encode cost](performance/2026-10.md#october-27-audio-passthrough-encode-cost)
- <a id="october-27-client-error-correction-and-a-link-test-before-the-first-bitrate-nuc"></a>[October 27: client error correction and a link test before the first bitrate (NUC)](performance/2026-10.md#october-27-client-error-correction-and-a-link-test-before-the-first-bitrate-nuc)
- <a id="october-27-av1-intra-refresh-and-recovery-after-a-lost-frame"></a>[October 27: AV1 intra refresh and recovery after a lost frame](performance/2026-10.md#october-27-av1-intra-refresh-and-recovery-after-a-lost-frame)
- <a id="october-27-hdr10-and-hdr-vivid-dynamic-metadata"></a>[October 27: HDR10+ and HDR Vivid dynamic metadata](performance/2026-10.md#october-27-hdr10-and-hdr-vivid-dynamic-metadata)
- <a id="october-26-holding-later-compositions-of-a-claimed-frame-not-kept"></a>[October 26: holding later compositions of a claimed frame (not kept)](performance/2026-10.md#october-26-holding-later-compositions-of-a-claimed-frame-not-kept)
- <a id="october-26-replying-from-the-address-the-client-reached-54"></a>[October 26: replying from the address the client reached (#54)](performance/2026-10.md#october-26-replying-from-the-address-the-client-reached-54)
- <a id="october-26-vrr-claims-follow-the-games-pictures"></a>[October 26: VRR claims follow the game's pictures](performance/2026-10.md#october-26-vrr-claims-follow-the-games-pictures)
- <a id="october-26-300-rc2-against-the-published-numbers"></a>[October 26: 3.0.0-rc.2 against the published numbers](performance/2026-10.md#october-26-300-rc2-against-the-published-numbers)
- <a id="october-25-webrtc-input-delay-on-the-780m-laptop"></a>[October 25: WebRTC input delay on the 780M laptop](performance/2026-10.md#october-25-webrtc-input-delay-on-the-780m-laptop)
- <a id="october-25-wi-fi-pacing-hint-on-a-real-laptop"></a>[October 25: Wi-Fi pacing hint on a real laptop](performance/2026-10.md#october-25-wi-fi-pacing-hint-on-a-real-laptop)
- <a id="october-25-webrtc-on-the-real-host-pacing-rtx-90-and-120-fps-4k-and-hdr-b5b"></a>[October 25: WebRTC on the real host, pacing, RTX, 90 and 120 fps, 4K and HDR (B5b)](performance/2026-10.md#october-25-webrtc-on-the-real-host-pacing-rtx-90-and-120-fps-4k-and-hdr-b5b)
- <a id="october-23-behaviour-across-client-link-speeds"></a>[October 23: behaviour across client link speeds](performance/2026-10.md#october-23-behaviour-across-client-link-speeds)
- <a id="october-24-link-rate-false-cuts-and-the-knee-hold-link-fix"></a>[October 24: link-rate false cuts and the knee hold (link-fix)](performance/2026-10.md#october-24-link-rate-false-cuts-and-the-knee-hold-link-fix)
- <a id="october-24-a-lossless-standing-queue-link-fix-delay-signal"></a>[October 24: a lossless standing queue (link-fix, delay signal)](performance/2026-10.md#october-24-a-lossless-standing-queue-link-fix-delay-signal)
- <a id="october-24-near-link-tuning-three-steps-tried-and-reverted-l6"></a>[October 24: near-link tuning, three steps tried and reverted (L6)](performance/2026-10.md#october-24-near-link-tuning-three-steps-tried-and-reverted-l6)
- <a id="october-24-beam-raced-pyrowave-on-the-desktop-client-b10-step-4"></a>[October 24: beam-raced PyroWave on the desktop client (B10 step 4)](performance/2026-10.md#october-24-beam-raced-pyrowave-on-the-desktop-client-b10-step-4)
- <a id="october-23-pyrowave-desktop-decode-stage-split-brief-1"></a>[October 23: PyroWave desktop decode stage split (brief 1)](performance/2026-10.md#october-23-pyrowave-desktop-decode-stage-split-brief-1)
- <a id="october-23-pyrowave-144-fps-pacing-and-async-encode-b4"></a>[October 23: PyroWave 144 fps pacing and async encode (B4)](performance/2026-10.md#october-23-pyrowave-144-fps-pacing-and-async-encode-b4)
- <a id="october-23-rust-engine-against-the-c-engine-on-android-b8"></a>[October 23: Rust engine against the C engine on Android (B8)](performance/2026-10.md#october-23-rust-engine-against-the-c-engine-on-android-b8)
- <a id="october-23-420-against-packed-444-on-text-and-ui-and-afmf-capture-b3-b7-measured-on-the-780m"></a>[October 23: 4:2:0 against packed 4:4:4 on text and UI, and AFMF capture (B3, B7), measured on the 780M](performance/2026-10.md#october-23-420-against-packed-444-on-text-and-ui-and-afmf-capture-b3-b7-measured-on-the-780m)
- <a id="october-23-stream-presets-b3"></a>[October 23: stream presets (B3)](performance/2026-10.md#october-23-stream-presets-b3)
- <a id="october-23-slice-delivery-b2-step-2f"></a>[October 23: slice delivery (B2 step 2f)](performance/2026-10.md#october-23-slice-delivery-b2-step-2f)
- <a id="october-23-per-frame-timing-record-baselines"></a>[October 23: per-frame timing record baselines](performance/2026-10.md#october-23-per-frame-timing-record-baselines)
- <a id="october-22-30-alpha2-gate"></a>[October 22: 3.0 alpha.2 gate](performance/2026-10.md#october-22-30-alpha2-gate)
- <a id="october-22-fence-ring-under-gpu-load"></a>[October 22: fence ring under GPU load](performance/2026-10.md#october-22-fence-ring-under-gpu-load)
- <a id="october-22-30-alpha1-hardware-gate"></a>[October 22: 3.0 alpha.1 hardware gate](performance/2026-10.md#october-22-30-alpha1-hardware-gate)
- <a id="october-18-timer-waits-and-idle-capture"></a>[October 18: timer waits and idle capture](performance/2026-10.md#october-18-timer-waits-and-idle-capture)
- <a id="october-17-loss-response-verification"></a>[October 17: loss-response verification](performance/2026-10.md#october-17-loss-response-verification)
- <a id="october-17-fresh-picture-throughput-diagnosis"></a>[October 17: fresh-picture throughput diagnosis](performance/2026-10.md#october-17-fresh-picture-throughput-diagnosis)
- <a id="october-17-installed-driver-fence-comparison"></a>[October 17: installed-driver fence comparison](performance/2026-10.md#october-17-installed-driver-fence-comparison)
- <a id="october-17-focused-250-comparisons"></a>[October 17: focused 2.5.0 comparisons](performance/2026-10.md#october-17-focused-250-comparisons)
- <a id="october-17-punktfunk-host-timing-and-paced-keyframes"></a><a id="existing-amf-frame-size-limit-at-the-observed-pace"></a>[October 17: Punktfunk host timing and paced keyframes](performance/2026-10.md#october-17-punktfunk-host-timing-and-paced-keyframes)
- <a id="capture-and-encoder-wakeups-on-windows"></a>[Capture and encoder wakeups on Windows](performance/2026-10.md#capture-and-encoder-wakeups-on-windows)
- <a id="customer-regression-checks-on-2026-10-02"></a>[Customer regression checks on 2026-10-02](performance/2026-10.md#customer-regression-checks-on-2026-10-02)
- <a id="video-packet-processing-after-the-first-20-candidate"></a>[Video packet processing after the first 2.0 candidate](performance/2026-10.md#video-packet-processing-after-the-first-20-candidate)
- <a id="october-2-latency-work"></a>[October 2 latency work](performance/2026-10.md#october-2-latency-work)
- <a id="october-4-capture-copies-and-conversion-beside-a-game"></a><a id="1080p-at-60-fps"></a><a id="against-vibepollo-20"></a>[October 4: capture copies and conversion beside a game](performance/2026-10.md#october-4-capture-copies-and-conversion-beside-a-game)
- <a id="controlled-comparison-with-the-original-c-fec"></a>[Controlled comparison with the original C++ FEC](performance/2026-10.md#controlled-comparison-with-the-original-c-fec)
- <a id="repeat-frame-encoder-capacity"></a>[Repeat-frame encoder capacity](performance/2026-10.md#repeat-frame-encoder-capacity)
- <a id="full-encrypted-moonlight-streams"></a>[Full encrypted Moonlight streams](performance/2026-10.md#full-encrypted-moonlight-streams)
- <a id="vibepollo-20-pyrowave-transport"></a>[Vibepollo 2.0 PyroWave transport](performance/2026-10.md#vibepollo-20-pyrowave-transport)
- <a id="october-7-pyrowave-recovery-feedback"></a>[October 7: PyroWave recovery feedback](performance/2026-10.md#october-7-pyrowave-recovery-feedback)
- <a id="october-7-wi-fi-and-unknown-route-pacing"></a>[October 7: Wi-Fi and unknown-route pacing](performance/2026-10.md#october-7-wi-fi-and-unknown-route-pacing)
- <a id="cpu-fallback-conversion"></a>[CPU fallback conversion](performance/2026-10.md#cpu-fallback-conversion)
- <a id="color-and-ownership-checks"></a>[Color and ownership checks](performance/2026-10.md#color-and-ownership-checks)
- <a id="october-5-wgc-startup-and-notification-experiment"></a>[October 5: WGC startup and notification experiment](performance/2026-10.md#october-5-wgc-startup-and-notification-experiment)
- <a id="october-5-lan-pacing-and-encoder-follow-up"></a>[October 5: LAN pacing and encoder follow-up](performance/2026-10.md#october-5-lan-pacing-and-encoder-follow-up)
- <a id="october-5-wgc-compute-copy-and-capture-startup-follow-up"></a>[October 5 WGC compute copy and capture startup follow-up](performance/2026-10.md#october-5-wgc-compute-copy-and-capture-startup-follow-up)
- <a id="october-5-rc3-selection-and-capture-recovery"></a>[October 5 rc.3 selection and capture recovery](performance/2026-10.md#october-5-rc3-selection-and-capture-recovery)
- <a id="october-5-av1-idle-recheck"></a>[October 5 AV1 idle recheck](performance/2026-10.md#october-5-av1-idle-recheck)
- <a id="october-5-rc8-capture-polling-and-rtss-audit"></a>[October 5 rc.8 capture polling and RTSS audit](performance/2026-10.md#october-5-rc8-capture-polling-and-rtss-audit)
- <a id="october-5-rc8-idle-physical-display-investigation"></a>[October 5 rc.8 idle physical-display investigation](performance/2026-10.md#october-5-rc8-idle-physical-display-investigation)
- <a id="october-5-rc8-installer-firewall-repair"></a>[October 5 rc.8 installer firewall repair](performance/2026-10.md#october-5-rc8-installer-firewall-repair)
- <a id="october-5-rc8-explicit-wgc-interval-correction"></a>[October 5 rc.8 explicit WGC interval correction](performance/2026-10.md#october-5-rc8-explicit-wgc-interval-correction)
- <a id="october-6-rc9-wgc-first-test-candidate"></a>[October 6 rc.9 WGC-first test candidate](performance/2026-10.md#october-6-rc9-wgc-first-test-candidate)
- <a id="october-6-offline-latency-audit"></a>[October 6 offline latency audit](performance/2026-10.md#october-6-offline-latency-audit)
- <a id="october-6-capture-phase-and-actual-presentation-investigation"></a><a id="guarded-ab-stress-and-compatibility-checks"></a>[October 6 capture phase and actual-presentation investigation](performance/2026-10.md#october-6-capture-phase-and-actual-presentation-investigation)
- <a id="october-6-follow-up-saturation-hdr-state-and-compatibility"></a><a id="saturation-diagnosis-and-queue-drain-rejection"></a><a id="hdr-state-correction-and-current-sdr-validation"></a><a id="final-native-virtual-hdr-pixels-excluding-physical-panel-calibration"></a><a id="native-controller-and-moonlight-62-command-checks"></a>[October 6 follow-up: saturation, HDR state and compatibility](performance/2026-10.md#october-6-follow-up-saturation-hdr-state-and-compatibility)
- <a id="october-7-rc17-against-rc2-on-the-october-4-fixture"></a>[October 7: rc.17 against rc.2 on the October 4 fixture](performance/2026-10.md#october-7-rc17-against-rc2-on-the-october-4-fixture)
- <a id="october-7-pyrowave-conversion-on-the-compute-queue"></a>[October 7: PyroWave conversion on the compute queue](performance/2026-10.md#october-7-pyrowave-conversion-on-the-compute-queue)
- <a id="october-7-two-frames-in-the-encoder"></a>[October 7: two frames in the encoder](performance/2026-10.md#october-7-two-frames-in-the-encoder)
- <a id="october-7-amf-low-latency-mode-and-av1-latency-mode"></a>[October 7: AMF low-latency mode and AV1 latency mode](performance/2026-10.md#october-7-amf-low-latency-mode-and-av1-latency-mode)
- <a id="october-7-how-much-bitrate-pyrowave-needs"></a>[October 7: how much bitrate PyroWave needs](performance/2026-10.md#october-7-how-much-bitrate-pyrowave-needs)
- <a id="october-7-pyrowave-decoded-end-to-end"></a>[October 7: PyroWave decoded end to end](performance/2026-10.md#october-7-pyrowave-decoded-end-to-end)
- <a id="october-7-pyrowave-bitrate-from-representative-pictures"></a>[October 7: PyroWave bitrate from representative pictures](performance/2026-10.md#october-7-pyrowave-bitrate-from-representative-pictures)
- <a id="october-7-444-from-amf"></a>[October 7: 4:4:4 from AMF](performance/2026-10.md#october-7-444-from-amf)
- <a id="october-7-where-wgc-loses-a-millisecond"></a>[October 7: where WGC loses a millisecond](performance/2026-10.md#october-7-where-wgc-loses-a-millisecond)
- <a id="october-7-amf-split-frame-encoding"></a>[October 7: AMF split-frame encoding](performance/2026-10.md#october-7-amf-split-frame-encoding)
- <a id="2026-10-07-send-pyrowave-fec-blocks-sooner"></a>[2026-10-07: send PyroWave FEC blocks sooner](performance/2026-10.md#2026-10-07-send-pyrowave-fec-blocks-sooner)
- <a id="october-7-input-on-the-control-thread"></a>[October 7: input on the control thread](performance/2026-10.md#october-7-input-on-the-control-thread)
- <a id="october-7-2026-amf-rate-control-and-recovery-keyframes"></a>[October 7, 2026: AMF rate control and recovery keyframes](performance/2026-10.md#october-7-2026-amf-rate-control-and-recovery-keyframes)
- <a id="october-7-pyrowave-release-picture-checks"></a>[October 7: PyroWave release picture checks](performance/2026-10.md#october-7-pyrowave-release-picture-checks)
- <a id="october-7-release-audio-continuity-under-cpu-load"></a>[October 7: Release audio continuity under CPU load](performance/2026-10.md#october-7-release-audio-continuity-under-cpu-load)
- <a id="october-7-116-fps-vrr-capture-wgc-and-ddx"></a>[October 7: 116 FPS VRR capture, WGC and DDX](performance/2026-10.md#october-7-116-fps-vrr-capture-wgc-and-ddx)
- <a id="october-12-single-pass-d3d11-420-conversion"></a>[October 12: single-pass D3D11 4:2:0 conversion](performance/2026-10.md#october-12-single-pass-d3d11-420-conversion)
- <a id="october-12-rubylight-229-released-package-refresh"></a><a id="native-virtual-hdr-results-october-12"></a><a id="pyrowave-decoded-pictures-and-quality-budgets"></a><a id="retained-amf-property-sweeps-october-12"></a>[October 12: Rubylight 2.2.9 released-package refresh](performance/2026-10.md#october-12-rubylight-229-released-package-refresh)
- <a id="october-14-hdr-and-recovery-fixes-2218"></a>[October 14 HDR and recovery fixes, 2.2.18](performance/2026-10.md#october-14-hdr-and-recovery-fixes-2218)
- <a id="october-14-conventional-video-pacing"></a><a id="conservative-startup-before-2219"></a>[October 14 conventional video pacing](performance/2026-10.md#october-14-conventional-video-pacing)
- <a id="october-14-frame-rates-above-60"></a>[October 14: frame rates above 60](performance/2026-10.md#october-14-frame-rates-above-60)
- <a id="october-14-keyframe-loss-on-a-slow-port"></a>[October 14: keyframe loss on a slow port](performance/2026-10.md#october-14-keyframe-loss-on-a-slow-port)
- <a id="october-15-pyrowave-sdk-patches-from-punktfunk"></a>[October 15: PyroWave SDK patches from Punktfunk](performance/2026-10.md#october-15-pyrowave-sdk-patches-from-punktfunk)
- <a id="october-15-where-host-latency-goes"></a>[October 15: where host latency goes](performance/2026-10.md#october-15-where-host-latency-goes)
- <a id="october-15-frame-push-from-rubylights-display-driver"></a>[October 15: frame push from Rubylight's display driver](performance/2026-10.md#october-15-frame-push-from-rubylights-display-driver)
- <a id="october-15-display-driver-and-frame-push-refactor"></a>[October 15: display driver and frame push refactor](performance/2026-10.md#october-15-display-driver-and-frame-push-refactor)
- <a id="october-18-pace-based-recovery-policy"></a>[October 18 pace-based recovery policy](performance/2026-10.md#october-18-pace-based-recovery-policy)
- <a id="october-24-predictive-claim-waits-under-vrr"></a>[October 24: predictive claim waits under VRR](performance/2026-10.md#october-24-predictive-claim-waits-under-vrr)
- <a id="october-24-beam-raced-pyrowave-gate-b10-step-4-opt-in-missed-its-default-on-gate"></a>[October 24: beam-raced PyroWave gate (B10 step 4, opt-in, missed its default-on gate)](performance/2026-10.md#october-24-beam-raced-pyrowave-gate-b10-step-4-opt-in-missed-its-default-on-gate)
- <a id="october-26-beam-raced-pyrowave-over-wi-fi-6e-to-the-780m-laptop-b10-quick-pass"></a>[October 26: beam-raced PyroWave over Wi-Fi 6E to the 780M laptop (B10, quick pass)](performance/2026-10.md#october-26-beam-raced-pyrowave-over-wi-fi-6e-to-the-780m-laptop-b10-quick-pass)
- <a id="october-26-beam-raced-pyrowave-gate-rerun-on-loopback-b10"></a>[October 26: beam-raced PyroWave gate rerun on loopback (B10)](performance/2026-10.md#october-26-beam-raced-pyrowave-gate-rerun-on-loopback-b10)
- <a id="october-27-ltr-recovery-on-h264-and-hevc-14-experimental-stays-off"></a>[October 27: LTR recovery on H.264 and HEVC (1.4, Experimental, stays off)](performance/2026-10.md#october-27-ltr-recovery-on-h264-and-hevc-14-experimental-stays-off)
- <a id="october-28-ltr-recovery-on-h264-and-hevc-with-header-rewrites-on-by-default"></a>[October 28: LTR recovery on H.264 and HEVC with header rewrites (on by default)](performance/2026-10.md#october-28-ltr-recovery-on-h264-and-hevc-with-header-rewrites-on-by-default)
