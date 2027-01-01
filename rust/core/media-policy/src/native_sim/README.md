# Native send budget

The table tests the pure policy with a simulated clock. Run the exact comparison from the repository root with

```sh
python3 tools/dev.py cargo -- test --locked --profile fixture -p butterpollo-media-policy --lib native_sim::baseline::matrix -- --ignored --nocapture
```

A difference prints the new table between `BEGIN TABLE` and `END TABLE`. Review the numbers before replacing [baseline.tsv](baseline.tsv). A regular test repeats a paired run and checks its gates and table entry. The existing [ABR baseline](../abr_sim/baseline.tsv) is independent.

## Reading the table

The case name gives the link model, Mbit/s, fps, round trip in ms, packet loss in percent (negative means bursts averaging four packets), router queue in ms, tracks and requested percentage of nominal bandwidth. The two seeds each run without files, with a download (`files=1`) and with both directions busy (`2`). The page has no pictures or media reports and sends only control messages. Runs last 20 s. Recovery runs have another 1.5 s of initial loss before the 20 s clean interval. Both senders have 500 ms to finish pending pictures.

* Picture scoring skips the first 500 ms. A hitch is a shown picture more than 5 ms later than the median delay of shown pictures **on its own track**. An incomplete picture and every dependent picture until a successful reference repair are hidden. The return path carries the loss report. A repair costs 150% of the usual allowance and pays the extra back through encoder debt as in the ABR model. The first keyframe costs 300%.
* `kbps` sums each track's mean target. `endKbps` is the final aggregate. `recoverUs` counts from the end of loss until the full requested rate holds to the end (0 if no deficit, 20,000,001 if still below). `base` is the paired file-free run. `seedMax` is the larger of the two file-free hitch counts. Rates and counts for `ref` and `gf16` come from today's single-stream simulation with its usual packetizer and its optional GF(2¹⁶) packetizer respectively. They have the same request, content seed, link, loss process, competing download and measurement interval. No single-stream comparison exists for multiple tracks or the host page. Those cells are zero.
* All times are µs. `99` gives nearest-rank p99 handoff to send. `+50` and `+99` use the extra arrival time for each matching pair received in both runs. Loss counts are separate. `stopMax` includes the first handoff and any retry, measured from each handoff. `answerMax` includes small answers, bulk ACKs and timeout probes. `answers` counts application answers. `acks` includes probes.
* `unsent` counts pictures still queued after draining. `router` and `socket` count packet drops at the bottleneck and receiver. `usb` counts 512-byte records sent and `retry` counts picture shards sent again. `gapMax` includes the first and last idle intervals. `downPm` and `upPm` give useful file bytes per thousand bytes of nominal residual capacity in that direction after foreground, USB and competing download deliveries. This estimates capacity from whole-µs serialization at each rate step. It omits Wi-Fi turns and buffer constraints and is noisy when TCP consumes nearly all residual room. `tcpKbps` is competing goodput over the full interval.
* `fall` drops from 150 to 60 Mbit/s after 1 s. `swing` uses the restaurant Wi-Fi trace distribution in both directions. `cubic` starts the same TCP download at 1.5 s on both sides, with the same loss model. `air` puts both directions through one queue and one Wi-Fi airtime model. The endpoints exchange foreground demand and split residual airtime. `move` forgets the path at 1 s and waits for a new report. `usb` keeps USB ready continuously. Other file cases offer a USB record every 10 ms. `24m` offers only 24 Mbit/s of files per direction.
* `small` and `busy` use two 256 KiB client sockets with separate reader pauses of 16 ms once a second. Pictures and files share one buffer. Sound and other small traffic use the second. `internet` uses one 256 KiB buffer for all traffic. The sender counts datagrams over the same drain interval, including control traffic. `busy` gives the sender 300 µs per ms, rotating against producer clocks. The last four columns show signed p99 changes against direct input and sound sends alongside today's picture sender on the same CPU.

## Scope of the model

The simulated sealer consumes one number per media packet. The real adapter will supply the result of sealing one datagram or use numbers already claimed by a worker. The simulator charges every send including control traffic. It uses 100 µs scheduling steps, 10 µs send calls and strided reports every 50 ms. Media, other traffic and bulk draw separate seeded erasures to avoid shifting the entire picture loss sequence when a file starts. Queue drops and changed picture sizes can still change which packets survive.

A train of 32 packets measures initial speed. The receiver reports fastest observed arrival spacing, low and high delay relative to modeled propagation, and its own foreground rate on shared air. The two sides have ideal clocks. The simulator never gives the sender the current capacity trace. After a move the old speed bounds the send clock until new arrivals can be measured. Each track uses one GF(2¹⁶) block per picture with at least four data and four parity shards. Short pictures use shorter shards. One capture is striped across tracks in priority order, rotating equal priorities.

The model approximates QUIC with cumulative ACKs every 10 ms when data arrives, timeout probes after three round trips (at least 50 ms) and a saturated source that replaces lost bytes. It models one radio queue and airtime turns without external Wi-Fi neighbours. Actual QUIC windows and ACK behavior, two independent radio contenders, clock error, processor time under the send lock and device behavior remain unmeasured.

## Results

The 44 cases and two seeds give 172 loaded rows and two host-page checks. Worst values below are over the paired runs. Times are milliseconds unless marked otherwise. The last two columns of the case name are tracks and request percentage.

| Gate | Worst row (seed, file directions) | Result |
| --- | --- | --- |
| Hitches within the two file-free seeds | `cubic-150-60-20-0-20-1-50` (0, either) | 173 vs 125, 32 of 172 rows over |
| Hidden at the same requested rate | `cubic-45-60-20--3-20-1-50` (0, 2) | 108 vs 97 today, 107 with GF16, 13 of 136 rows over today's count |
| Input arrival p99 added ≤ 2 | `swing-150-60-20-0-100-1-30` (1, 2) | 75.441, 4 rows over |
| Sound arrival p99 added ≤ 2 | `cubic-45-60-20-0-20-1-50` (0, 2) | 12.531, 10 rows over |
| Microphone arrival p99 added ≤ 2 | `swing-150-60-20-0-100-1-30` (1, 2) | 23.638, 4 rows over |
| Answers within 50 plus RTT | `busy-150-60-20-0-20-1-50` (1, 2) | 8.952, every answer sent. Host page alone 0.447 |
| Longest file gap outside competing downloads ≤ 1 s | `busy-150-60-20-0-20-1-50` (0, either) | 0.983 s. At 5 and 10 Mbit/s the longest gaps were 0.550 and 0.241 s |
| Full rate within 20 s after loss ends | `recover-45-120-20--3-20-1-50` (1, either) | 13.692 s, all 12 rows recovered |

* Every picture queue drained. The receiver dropped no packets. Input and sound left within 0.769 and 0.439 ms at p99. Stop and revoke took at most 0.783 ms. All three maxima were on the busy CPU. Against direct senders with that CPU, p99 send was unchanged, input arrival rose by at most 0.176 ms and sound arrival fell by 0.512 ms.
* With the 150 to 60 Mbit/s step, p99 input and sound additions peaked at 0.894 and 0.883 ms. Feedback about the step arrives after some excess packets have already entered the router. The 20 ms queue dropped up to 46 packets, including one sound packet, with up to four hidden pictures. The 200 ms queue held them but added up to six hitches.
* The swinging trace can change speed every 200 ms. Each sender reacts to its last report. A sudden deep trough can fill the router before the first delayed ACK returns. Even with downloads alone, feedback traverses the swinging return path. On the steady competing download, even a small change in offer time can shift Cubic's subsequent losses and queue cycles. A file can stop for 18.451 s when that queue persists. The competing flow retained 88.6% of its file-free goodput in the worst case. This does not meet the hitch gate.
* At 150 Mbit/s, 60 fps, 20 ms RTT and 3% burst loss, the lowest mean aggregate targets across seeds and loads for one, two and four tracks were 71.1, 73.1 and 59.9 Mbit/s. A burst can exceed four packets. Once a block fails, both the repair and the changed bitrate affect later packet counts.
* With a 256 KiB receiver and a 75 Mbit/s request, the two-socket setup held 75 Mbit/s. One socket limited pictures to 63.446 Mbit/s to share the 16 ms packet allowance. Files can make progress without getting half the nominal leftover capacity, especially with a small buffer, a congested path or shared air. The old half-capacity target remains unproven.
