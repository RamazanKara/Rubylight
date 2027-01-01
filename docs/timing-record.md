# Timing record (3.0 A8, measure only)

[Rubylight docs](README.md) › [For developers](README.md#for-developers)

For a stutter during play, follow [Send a timing report](troubleshooting.md#send-a-timing-report-for-a-stutter). Run `python3 rust/release/timing_report.py stream-timing.zip` for a summary or add `--json` for tools. The reader works in memory and accepts one-sided reports. It pairs pictures by segment and relative number, estimates cross-clock intervals only with bounded clock evidence, and distinguishes missing measurements from reported loss. The [paired API](native-api.md) describes the exchange. The flags and CSV workflows below remain available for repeatable measurements.

The record of each frame's times on the host and the device, made for Rubylight 3.0 and in use since. Nothing here changes how a frame is captured, encoded, sent, decoded or shown. No `PROTOCOL_VERSION` change; stock Moonlight sees no difference.

Section 2 is the reference for the record's format, the join and the report (`rust/release/timing_report.py` and code comments cite it). Sections 1 and 3 record what was missing on 2026-10-22 and what was decided then. [Performance](../rust/performance/2026-10.md#october-23-per-frame-timing-record-baselines) has the measured baselines.

## 1. What exists and what is missing

| Point | Where it is stamped today | Reaches the other side? | Gap |
| --- | --- | --- | --- |
| Game present | RTP timestamp from `present_timing::Stamper` (WGC + DXGI ETW refine), else the capture's present stamp (`video_send.rs` / `pyrowave_send.rs`, `stamp`) | Yes: every packet; common-c `presentationTimeUs` = `rtp × 1000 / 90` on the media clock | None. The host record needs its µs value. |
| Capture present | `Stamps::presented` (DDA LastPresentTime, WGC SystemRelativeTime, or arrival) | No | Absolute value not on the wire |
| Capture | `Stamps::acquired` | No (folded into 0x5536 `queue_us`) | Not split out |
| Hold/claim, convert | `published`, `claimed` | No (in `queue_us`) | Convert not split out |
| Encode submit | `Stamps::submitted` | As `present + queue_us` | Only relative to present |
| Encode complete | `Stamps::encoded` | As `+ encode_us` | Only relative |
| First / last packet sent | `first_sent`, `last_sent` | As `host_us`, `send_us` | Only relative |
| PyroWave, all host points | `pyrowave_send.rs` carries no `Claim` | **No 0x5536 records and no stage samples** | Missing |
| Client first packet | common-c / nightjar-core `receiveTimeUs` | Nightjar CSV `receive_ns` | None |
| Frame assembled | `enqueueTimeUs` | Nightjar CSV `enqueue_ns` | None |
| Decoder input / output | `MediaCodecDecoderRenderer` | CSV `decoder_input_ns`, `decoder_output_ns` | None |
| Present | `OnFrameRenderedListener` / release | CSV `render_ns`, `release_ns` | None |
| Clock offset | `present_clock::ClockOffset` fed by 0x5537 | Overlay "host to present" only | Probes run only with *host frame times* on; offset never exported |

So the client stages already exist (`FrameLatencyStats.CSV_HEADER`). The missing parts are: absolute host times per frame, capture and convert split out, PyroWave host stamps, clock sync independent of VRR presentation, the offset in the record, a host-side record for receivers that cannot speak 0x5536/0x5537, and the report script. 0x5536 and its extension are in [control-messages.md](control-messages.md#0x5536-host-timing).

## 2. Record design

### Clock domains

- **Host media clock**: µs since `media_epoch` (set when video starts, `stream.rs`). 0x5537 replies and RTP timestamps use it. All host columns are on this clock.
- **Client clock**: Nightjar uses `System.nanoTime()` (CLOCK_MONOTONIC). The Rust engine's probe uses the same clock ([`platform.rs`](../client/protocol/android/src/platform.rs)).
- **Join**: `client = host + offset`, so host times map to `host_us + offset`. The report converts client times to the host clock.

### 0x5536 extension (rubylight-protocol, appended fields)

The v1 report has a header (`version, count, reserved, reserved`) followed by `count × 20` bytes. The current Rust and Java decoders check only `len ≥ 4 + count × 20` and ignore the reserved bytes. Extension:

- Header byte 2 is `extra`, the bytes per record in a trailing block. It is `0` in v1 and `16` now. The version stays `1`.
- After the v1 records, `count × extra` bytes follow. For each record: `presented_at_us` u64 (capture present on the media clock), `capture_us` u32 (presented to acquired), `convert_us` u32 (claimed to submitted). A decoder reads the first 16 bytes of each entry and skips the rest, so later fields can be appended.
- It is valid only if `capture_us + convert_us ≤ queue_us`. If not, the client drops the extension and keeps the base records.
- An extended report carries at most 17 records (616 bytes, `HOST_TIMING_EXTENDED_MAX_RECORDS` in the protocol crate). The Rust and Java decoders accept counts up to 32 and ignore trailing bytes, but older Nightjar builds' patched common-c (`host-timing.patch`) hands 0x5536 to Java only if the message is at most 644 bytes, and `4 + 36 × N` exceeds that from N = 18. The last version of that patch accepted up to 1156 bytes (`4 + 36 × 32`); it is no longer in the tree.
- The API is additive: `HostTimingExtra`, `HostTiming::encode_report_with(&[(HostTiming, HostTimingExtra)])` and `decode_report_with(&[u8]) -> Option<Vec<(HostTiming, Option<HostTimingExtra>)>>`. `encode_report`/`decode_report` are unchanged, so existing callers keep compiling.

The client derives these from the extension: capture present = `P`, acquired = `P + capture_us`, submit = `P + queue_us`, encoded = submit + `encode_us`, last sent = `P + host_us`, first sent = last sent − `send_us`. Hold + claim = `queue − capture − convert`, and packetize + pacing = `residual_us()`. Game present comes from the frame's RTP µs, which the client already has.

### Host-side record (opt-in)

Set `BUTTERPOLLO_TIMING_RECORD=<dir>` on the host process. It is unset by default and has no UI. While unset, no thread and no file exist. When set, each video stream writes `<dir>\host-<stream_id>.csv`:

```
# rubylight timing record 1
# media_epoch_qpc_ms=<QPC ms at media_epoch, as clock_ms() in moonlight_client.c>
# codec=<h264|hevc|av1|pyrowave> capture=<wgc|ddx|dxgi|idd-push> present_source=<etw|capture>
wire_frame,rtp_us,present_us,acquired_us,published_us,claimed_us,submitted_us,encoded_us,packetized_us,prepared_us,first_sent_us,last_sent_us,first_unit_us,early_blocks
...
# dropped=<rows dropped because the writer fell behind>
```

`capture` is the stream's capture method (`auto` is recorded as `wgc`); `present_source` is `etw` when the ETW present tracker stamped the game's presents (WGC only), else `capture`. All values are integer µs on the media clock. `first_unit_us` and `early_blocks` are empty unless the frame was streamed (below); records written before they existed end at `last_sent_us`, and the report reads both. The send thread does a non-blocking `try_send` into a bounded channel (4096 rows) at the point where `host_timings.record` is called today. A writer thread does the file IO. A full channel drops rows and counts them, and never blocks the send thread.

#### Streamed frames (`video_slice_delivery`)

A P-frame the host sends block by block while the encoder still produces it has its first blocks on the wire before its last slice exists. Its points are the same as for any frame, but `first_sent_us` can precede `encoded_us`:

- `encoded_us` is when the encoder's **last** slice was in the host's hands, as for a whole frame, so `encode` is the encoder's whole time. `first_unit_us` is when its **first** slice was, and `early_blocks` is how many FEC blocks were built before the last slice arrived.
- `packetized_us` is when packetizing began on the first slice, `prepared_us` equals `first_sent_us` (the first packet of block 0), and `last_sent_us` is the last packet of the **last** block.
- The host's own stages (`Stamps::stages`, the 0x5536 `encode_us` and `send_us`, the `stages` figures in the status JSON) count a point that falls before the one preceding it as reached with it, so no stage is negative and they still add up to present to last packet. For a streamed frame the encoder's time ends at `encoded_us`, `packetize`, `send_queue` and the start of `send` are zero, and `send` is the tail after the encoder: `last_sent_us` minus `encoded_us`. `Stamps::overlap()` is `encoded_us - first_sent_us`, the time the first block was on the wire before the encoder finished.
- `timing_report.py` reports, for a frame with `first_unit_us`: `encode` as above, `packetize_pace` from `first_unit_us` to `first_sent_us` (the first block's packetizing and pacing, inside `encode`), `overlap` = `encoded_us - first_sent_us` (floored at zero; zero when nothing left early), and `send` from the later of `first_sent_us` and `encoded_us` to `last_sent_us`. `packetize_pace` and `overlap` lie inside `encode`, so a streamed frame's stages are not a partition of `host_total`. The overlap row appears only when a streamed frame is in the record.
- Frames the host does not stream (keyframes, recovery frames, frames the plan cannot split) are joined and stamped as before.

### Client record

- **Nightjar latency CSV** (`FrameLatencyStats.CSV_HEADER` on Android; Nightjar desktop writes the same file): nine columns follow `callback_delay_ms`, the existing ones keeping their order: `rtp_host_us` (game present), `host_present_us`, `host_acquired_us`, `host_submitted_us`, `host_encoded_us`, `host_first_sent_us`, `host_last_sent_us`, `clock_offset_us`, `clock_rtt_us`. Later columns, such as the present scheduler's `sched_vsync_ns` to `drop_reason`, come after them, so read columns by name. Host columns are µs on the host clock. A column is empty when its source is missing (no extension, report lost, or no 0x5537). The offset and RTT are read once per CSV flush, outside the stats lock, for the newest exchange. Drift within one flush is about 50 µs/s at most.
- **Test receivers** (`BUTTERPOLLO_TEST_TIMING_CSV`, `frames.csv`): `moonlight_client.c` stays as it is. nightjar-cli appends the same nine columns after its existing ones. `csv.DictReader` users are unaffected.

### Join and error bound

Run `python3 rust/release/timing_report.py client.csv --host-record recordings/`
to pair a client recording with its host. Frame numbers restart on reconnect.
If the directory holds multiple streams, the report matches the client's
`host_present_us` against host frames before dropping warmup. It requires a
unique match with at least one positive timestamp and no conflicting stamps.
For older clients without these timestamps, pass the matching
`host-<stream_id>.csv` file from the session log directly.

The report script picks the join mode per file and prints it next to every result.

1. **clock_sync** (Nightjar, nightjar-cli): per row, `offset = clock_offset_us`. `ClockOffset` uses the shortest-RTT exchange of the last ~8 s and carries it forward by the measured drift. Asymmetry error is at most `rtt_best / 2`. The host's receive and send stamps and any socket delay lie inside the round trip, so the bound holds. Granularity is 1 µs. The report prints `± rtt/2` (the session's median `clock_rtt_us / 2`) beside every cross-clock stage. Stages within one clock are exact.
2. **shared_clock** (loopback on this PC, C receiver): host and receiver both read QPC. The receiver's `first_packet_us` and `assembled_us` count from its own start (common-c `PltGetMicroseconds`), but `arrival_ms` is absolute QPC: exactly the assembly time with a hardware decoder, the start of decoding (assembly plus the software queue) otherwise. The report rebases with `base_us = min over rows of (arrival_ms × 1000 − assembled_us)` (the minimum strips the queue) and uses `offset = media_epoch_qpc_ms × 1000 − base_us`, with `client = host + offset` as in mode 1. The bound is 0 up to the clock's granularity. Rows are joined by `wire_frame`. This mode is also the reference for checking that mode 1 stays within its bound.
3. **min_owd** (C receiver on another machine, for example the NUC under Linux): `offset = min over frames (first_packet − first_sent)`. Cross-clock stages then show the one-way delay *above the minimum*, and end-to-end is understated by the minimum one-way delay. The report labels these as lower bounds.

### Stages reported (median, p95, p99, n, in ms)

Host: `game_to_present` (RTP to capture present, ETW only), `capture`, `hold_claim`, `convert`, `encode`, `packetize_pace` (encoded to first sent), `send` (first to last packet), `host_total` (present to last sent). Cross-clock (±bound): `network_first` (first sent to first packet; the host stamps "first sent" when the first send call returns, so on loopback, where the packet arrives during that call, it is a few tens of microseconds negative), `network_last` (last sent to assembled), `end_to_end` (game present to client present). Client: `assemble` (first packet to assembled), `client_queue` (assembled to decoder input), `decode`, `display` (decoder output to present), `client_total`. The report also counts host rows without a client row (lost or never shown) and client rows without host data (report lost).

Cadence (B1; each is one row of n, median, p95, p99, and is left out of the table when it has no pairs): the series are taken in frame-number order and each frame is paired with the previous one that has the stamp. `present_interval` is the gap between the game's present times of adjacent frames, the content's own cadence (the host record's rows, so it includes frames the client lost; consecutive rows are paired, so a static repeat, which has no row but uses up a frame number, shows as one long interval). `host_cadence_error` is `|(last_sent_i - last_sent_{i-1}) - (present_i - present_{i-1})|`, the cadence the host adds; it is judged against the present stamp, or the RTP stamp when a row has none, and uses the host record's rows when there is one, otherwise the client file's host columns. `client_present_interval` is the gap between `render_ns` of adjacent shown frames and `client_cadence_error` is `|render_ns gap - rtp_host_us gap|` over consecutive shown frames. `arrival_interval` and `arrival_cadence_error` are the same two against `enqueue_ns` (assembled, before the decoder); they need no display, so they also work for a frames.csv. A frame that never showed (lost, or dropped by the client) is skipped: the error of a pair that spans it is kept, since the shown gap should still equal the content's gap, but the client's interval is reported for adjacent frame numbers only. A pair whose stamps are on different clocks (a present time against an RTP stamp) has no error. RTP stamps are differenced the short way round the 32-bit wrap. No clock offset is involved, so these rows have no bound. `--skip-first SECONDS` leaves the warm-up out of every row (the first frame whose time is that late is the cutoff on both sides, read from one clock column per file). `rust/release/cadence_matrix.py` runs the host's cadence across stream rates, codecs and the VRR hint with these rows. The percentiles are nearest-rank like the other rows, so p99 is meaningful from a few hundred pairs.

The 5 s `stream timings` line carries the capture's age when the stream takes it, from its acquire: `capture_age_at_claim_ms` (acquire to the pacer's claim) and `capture_age_at_submit_ms` (to the encoder's submit), each p50/p95/p99. They show whether the claim tick follows the content's frame phase: a fixed tick unrelated to it spreads the age across up to one content frame interval. The same two are `acquire_to_claim` and `acquire_to_submit` in the stage snapshot and the `stages=trace` picture line. `cadence_matrix.py` groups: `core` and `codecs` (a 90 Hz game family at 90/120/144 fps), `sixty` (60 Hz game, 60 fps) and `surplus` (120 and 240 Hz game, 60 fps).

### Trace an individual hitch

Export **Settings → Debug → Export latency CSV** in Nightjar after the affected stream. The usual support logs summarize whole windows and cannot pair each host send with its arrival. For a 120 fps stream, start with a gap of one and a half frame periods. For 60 fps use 25 ms.

```sh
python3 rust/release/timing_report.py latency.csv --skip-first 5 --gaps-ms 12.5 --json timing.json
```

Each row follows two consecutive frame numbers. Every column measures the interval between those pictures at one checkpoint, so a fixed clock offset cancels out. The table shows the 20 largest gaps from assembly onward. The JSON `gaps.events` contains every matching pair. Missing values stay empty. Skipped and duplicate frame numbers break a pair. A backward render timestamp invalidates both intervals touching it. With a C receiver use `frames.csv --host-record <record-directory>`. Its last checkpoint estimates decode completion from assembly and decode duration.

Read from left to right. A gap at `host_present` was already present before encoding. A rise between `first_sent` and `last_sent` shows that sending took longer, including pacing. Compare `first_packet` with `first_sent`, and `assembled` with `last_sent`. A gap that appears by assembly can include transport, packet recovery and receiver scheduling. The first column crossing the threshold is a clue. Stages can overlap, a missing stamp can hide an earlier gap, and a release time does not confirm scanout. Check `sent_and_assembled_pairs` before drawing conclusions about the path between devices.

### What a moonlight-common-c receiver provides

Stock common-c has no API to send 0x5536 or 0x5537, so `rust/tests/moonlight_client.c` gets no host stamps over the wire. Its `frames.csv` already has `wire_frame`, `first_packet_us` and `assembled_us` (its own clock), `arrival_ms` (absolute QPC or CLOCK_MONOTONIC ms, about assembled), `decode_ms` (decode starts in the callback, so there is no separate queue), `render_qpc` (test renderer only) and `host_ms` (the frame-header latency). Combined with the host-side record it gives every host stage, plus `assemble` and `decode`. With the shared clock it also gives exact cross-clock stages, and with min_owd lower bounds. It does not give MediaCodec queueing or display. Nightjar's patched common-c engine and its Rust engine both do speak 0x5536/0x5537.

## 3. Decisions

Decided 2026-10-22. Revisit if the user says so.

- Nightjar always sends clock sync probes when the host announces 0x5537 (4 packets of 16 bytes a second). No setting.
- The host-side record is an env var only (`BUTTERPOLLO_TIMING_RECORD`). It gets a config key only if a user-facing need comes up.
- On the NUC, if nightjar-cli doesn't build in the test image, those baselines report the network and end-to-end stages as lower bounds and say so.
