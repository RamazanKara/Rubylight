# Native send budget

The table tests pure policy on a simulated clock. Run the four pairs of seeds together on x86-64 Windows, where the ABR model's floating-point controller decisions are pinned.

```sh
python3 tools/dev.py cargo -- nextest run --locked --cargo-profile fixture -j 4 -p butterpollo-media-policy --run-ignored ignored-only -E 'test(native_sim::baseline::matrix_)'
```

On a difference, run with `--no-capture` for the pair between `BEGIN TABLE` and `END TABLE`. Review the numbers before replacing [baseline.tsv](baseline.tsv). A regular test repeats a paired run and checks its gates and table entry. The existing [ABR baseline](../abr_sim/baseline.tsv) is independent.

## Reading the table

The case name gives the link model, Mbit/s, fps, round trip in ms, packet loss in percent (negative means bursts averaging four packets), router queue in ms, tracks and requested percentage of nominal bandwidth. Each of 43 media cases has eight seeds, a file-free run (`base`), a download (`files=1`) and both directions busy (`2`). The 44th case sends only control messages, without media reports. Runs last 20 s. Recovery runs have another 1.5 s of initial loss before the 20 s clean interval. Both senders have 500 ms to finish pending pictures.

* Picture scoring skips the first 500 ms. A hitch is a shown picture more than 5 ms later than the median delay of shown pictures **on its own track**. An incomplete picture and every dependent picture until a successful reference repair are hidden. The return path carries the loss report. A repair costs 150% of the usual allowance and pays the extra back through encoder debt as in the ABR model. The first keyframe costs 300%.
* A slower sender shifts its own median and can appear smoother. Keep own-median hitches for diagnosis only. Score both senders against the **same** per-track threshold, today's median + 5 ms, on the same link and seed. Use today's TCP run for the changing-link file comparison. `Late` counts pictures above this threshold plus hidden pictures. `Uneven` counts consecutive shown pictures whose completion interval differs from the capture interval by more than 5 ms, plus hidden pictures.
* `P99` and `Median` pool all shown picture delays, in µs. `Past50` counts delays over nominal one-way propagation plus 50 ms. `Freezes` counts gaps over 50 ms between completions on each track. `base` is native alone, `ref` today alone, `file` native with files, `tcp` today's comparison. Use the rows with `files=1` to count each file-free run once.
* Compare the mean paired difference in each measure with one sample standard deviation of the eight paired differences. Print the raw means as well. This describes the seed spread, without a significance claim. The table pins each seed exactly. Set `NATIVE_SIM_OTHER_SEEDS=1` with `--no-capture` to also print seeds 8–15 without changing the saved comparison.
* `kbps` sums each track's mean target. `endKbps` is the final aggregate. `recoverUs` counts from the end of loss until the full requested rate holds to the end (0 if no deficit, 20,000,001 if still below). `ref` and `gf16` are today's single-stream simulation with its usual packetizer and its optional GF(2¹⁶) packetizer. Both have the same request, content seed, link, pauses, scheduling limit and measurement interval as the native run. For multiple tracks the reference models independent senders sharing the link, capture clock and content, each requesting an equal share. The host page has no pictures.
* All times are µs. `99` gives nearest-rank p99 handoff to send. `+50` and `+99` use the extra arrival time for each matching pair received in both runs. Loss counts are separate. `stopMax` includes the first handoff and any retry, measured from each handoff. `answerMax` includes small answers, bulk ACKs and timeout probes. `answers` counts application answers. `acks` includes probes.
* `unsent` counts pictures still queued after draining. `router` and `socket` count packet drops at the bottleneck and receiver. `initialSocket` counts the subset sent before the first reader-stall report arrived. `usb` counts 512-byte records sent and `retry` counts picture shards sent again. `gapMax` includes the first and last idle intervals. `downPm` and `upPm` give useful file bytes per thousand bytes of nominal residual capacity in that direction after foreground, USB and competing download deliveries. This estimates capacity from whole-µs serialization at each rate step. It omits Wi-Fi turns and buffer constraints and is noisy when TCP consumes nearly all residual room.
* `fall` drops from 150 to 60 Mbit/s at 1 s. `swing` uses the restaurant Wi-Fi trace distribution in both directions. `cubic` starts the same foreign TCP download at 1.5 s on both sides. For these three families, the comparison sender also starts one TCP file per requested direction at time zero. Otherwise the comparison is today's sender alone. `tcpKbps`, `baseTcpKbps`, `refTcpKbps` and `tcpForeignKbps` measure the foreign download in the loaded native, file-free native, file-free legacy and comparison runs. `downKbps` and `upKbps` measure useful native file bytes. `tcpDownKbps` and `tcpUpKbps` count 1,460 useful bytes per acknowledged 1,500-byte TCP packet. Other `tcp` columns describe the comparison sender. The six `delta` columns give signed differences in absolute p99 send and arrival delay against that sender.
* `air` puts both directions through one queue and one Wi-Fi airtime model. The endpoints exchange foreground demand and split residual airtime. `move` forgets the path at 1 s and waits for a new report. `usb` keeps USB ready continuously. Other file cases offer a USB record every 10 ms. `24m` offers only 24 Mbit/s of files per direction.
* `small` and `busy` use two 256 KiB client sockets with separate reader pauses of 16 ms once a second. Pictures and files share one buffer. Sound and other small traffic use the second. `internet` uses one 256 KiB buffer for all traffic. The reference already had the same picture pauses and busy CPU. It now includes direct sound, input and microphone traffic in every family and puts sound in the picture socket on the one-socket path. `busy` gives both senders 300 µs per ms, rotating against producer clocks.

## Model limits

The simulated sealer consumes one number per media packet. The simulator charges every send including control traffic. It uses 100 µs scheduling steps, 10 µs send calls and strided reports every 50 ms. Media, other traffic and bulk draw separate seeded erasures to avoid shifting the entire picture loss sequence when a file starts. Queue drops and changed picture sizes can still change which packets survive.

A train of 32 packets measures initial speed. The receiver reports fastest observed arrival spacing, low and high delay relative to modeled propagation, and foreground rate on shared air. The two sides have ideal clocks. The simulator never gives the sender the current capacity trace. After a move the old speed bounds the send clock until new arrivals can be measured. Each track uses one GF(2¹⁶) block per picture with at least four data and four parity shards. Short pictures use shorter shards. One capture is striped across tracks in priority order, rotating equal priorities.

The model approximates QUIC with cumulative ACKs every 10 ms when data arrives, timeout probes after three round trips (at least 50 ms) and a saturated source that replaces lost bytes. TCP uses the existing Cubic model with an implicit return time for ACKs. It does not put ACK bytes on the opposite link. The radio model has one queue and airtime turns without external Wi-Fi neighbours. Actual QUIC windows and ACK behavior, independent radio contenders, clock error, processor time under the send lock and devices remain unmeasured.

## Picture choices

With the eight saved seeds, one repair in flight per track and a two-capture admission limit cut the mean swing p99 from 138.45 to 62.59 ms. A skipped capture counts as missing and leaves its slot in the file comparison. Using the full measured speed instead of following arrival spacing cut the count over 50 ms from 12.38 to 11.00. The four-fifths port pace needs a floor for the four repair packets per block. Without it every scored picture on the 5 and 10 Mbit/s links was late or missing.

Feeding the current controller's block reaction into this pace improved swing p99 from 62.97 to 59.26 ms, but left the same 28 of 43 cases within the spread on all six measures. The late-or-missing comparison passed in 41 cases instead of 42, and steady file comparisons passing all six fell from 50 to 48 of 68. Keep the aggregate reaction. Neither variant used the post-loss slowdown.

At 150 Mbit/s, 120 fps, 2 ms round trip, 3% burst loss, a 20 ms queue and one track asking for half the link, timely resends reduced late or missing pictures from 104.13 to 91.88 and hidden pictures from 99.50 to 86.38. Mean target rose from 14.95 to 23.48 Mbit/s. The roughly 75 Mbit/s seen in a previous single run occurred in only one of these eight seeds.

## Receiver cap

One socket, 60 fps, eight seeds, no files. The faster probe let picture bursts exceed the rolling socket window after a clean report. The bounded probe reclaims one packet of the target allowance after each clean report. It withdraws the increase on loss, a growing or standing queue or stale feedback. Actual grants still count every datagram against the 16 ms limit, including control traffic. Files get no increase.

| Receiver | Mbit/s at 900 / 150 | Late or missing at 900 / 150 | Uneven or missing at 900 / 150 |
|---|---:|---:|---:|
| Today | 238.66 / 75.00 | 80.25 / 15.50 | 120.75 / 30.75 |
| Fixed after a stall | 55.65 / 53.35 | 14.25 / 8.75 | 27.13 / 24.63 |
| Faster probe | 95.05 / 73.31 | 49.38 / 29.88 | 64.13 / 52.13 |
| Bounded probe | 60.73 / 58.78 | 31.13 / 20.75 | 53.13 / 58.88 |

Only the faster probe lost packets after the first stall report. Neither probe reaches 200 and 70 Mbit/s with equivalent smoothness. The modeled socket holds 119 packets, under 88 Mbit/s on the wire if a 16 ms pause must fit at any time, even before reserving room for control. Keep the bounded probe for simulator work. The fixed allowance is the safer choice for playback pending device evidence.

## Encoder and file checks

The encoder check supplies a seeded 64-sample service-time window. Four samples above one frame period block a raise, three permit it, and cuts remain immediate. The regular matrix supplies no service delay. Actual encoder service measurements are still needed.

Rate history covers the current and previous two seconds. A peak that drains within a report can leave room for a file packet. A rising delay floor, a standing queue or stale reports still close the file window. Each side reports its own pressure without echoing the other side's signal. A zero estimate of spare room requires evidence of faster delivery before a probe. The first additive increase out of a trickle uses the measured rate, with the usual headroom still applied to the grant. Uploads also leave the next scheduled input clear where a packet fits between inputs. Their foreground clock can recover from a slow initial train.

With only a trickle on large rate swings, the worst mean added input p99 was 41.65 ms and one upload stopped entirely. With return pressure and input scheduling it fell to 7.69 ms and all active directions made progress. A competing download could still keep a file paused for 17.46 s.

Counts below give passing case and direction pairs. Each of the 43 media cases has one file-free comparison. Steady cases compare with native without files, changing cases with today's stream and its TCP file. Each group uses all eight seeds.

| Check | 0–7 | 8–15 |
|---|---:|---:|
| File-free, late or missing | 42/43 | 41/43 |
| File-free, uneven or missing | 42/43 | 42/43 |
| File-free, p99 | 35/43 | 36/43 |
| File-free, over 50 ms and freezes | 43/43 | 43/43 |
| File-free, median | 28/43 | 30/43 |
| File-free, all six | 27/43 | 28/43 |
| Steady files, all six | 48/68 | 50/68 |
| Changing links with files, all six | 18/18 | 18/18 |
| Changing links, also mean added input, sound and mic p99 below 10 ms and no higher than TCP | 15/18 | 14/18 |

The largest file-free deadline miss was beside a clean competing download at 45 Mbit/s, 275.88 vs 179.13 late or missing in the first set and 252.38 vs 175.88 in the second. Before adding the port margin, 35 of 43 cases passed all six checks on the first set. The margin and the receiver probe each cost passing cases. A matching saved table checks repeatability. It does not certify playback quality.
