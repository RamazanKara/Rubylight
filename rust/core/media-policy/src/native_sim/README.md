# Native send budget

The table covers policy decisions only. Run its exact comparison from the repository root with

```sh
python3 tools/dev.py cargo -- test --locked --profile fixture -p butterpollo-media-policy --lib native_sim::baseline::matrix -- --ignored --nocapture
```

A changed run prints the new table between `BEGIN TABLE` and `END TABLE`. Review the numbers before replacing [baseline.tsv](baseline.tsv). The regular test repeats a paired run and checks it against the table.

## Reading a row

The case name gives the link model, Mbit/s, fps, round trip in ms, packet loss in percent (negative means bursts averaging four packets), router queue in ms and track count. Each 2.5 s case runs without bulk, with downloads and with downloads plus uploads. Each loaded direction also sends one 512-byte USB record every 10 ms. The two directions have independent bottlenecks. Random loss draws are paired across runs by separating pictures, bulk and the remaining traffic. All packets in one direction share one router and one receiver.

The aggregate requested encoder rate is half the nominal link speed. Pictures use the same seeded size variation and initial keyframe debt as the ABR simulation. Each track gets a separate GF16 block. A picture completes on the first sufficient set of shards, including repairs. The feedback return path carries gaps, block status and strided arrival reports. A train of 32 packets measures serialization before sending and after a confirmed move. QUIC flight is released by batch after a simulated round trip. A failed transfer packet spends wire time and earns no goodput. This does not model QUIC's packetization, buffers inside an OS, or exact ACK and loss timers.

* All times are µs. `99` gives the nearest-rank p99 handoff to send. `+50` and `+99` use the extra arrival time for each matching pair that arrived in both runs. Loss counts are separate. `stopMax` includes the first handoff and retries after a loss, measured from each handoff.
* `unsent` counts pictures still queued after a 150 ms drain. `router` and `socket` count packets dropped at the bottleneck and in the receiver. `usb` counts records sent and `retry` counts picture shards sent again.
* `downPm` and `upPm` give useful file bytes per thousand bytes of remaining capacity. Capacity uses the model's whole-µs serialization at the nominal rate, less foreground bytes, USB and competing download deliveries. This is an upper bound on usable capacity on Wi-Fi. `gapMax` includes the first and last idle intervals. The `24m` cases offer only 24 Mbit/s even when capacity is higher.
* `kbps` is the mean encoder target per track. `late` includes missing pictures and those taking longer than one frame plus 5 ms, including propagation, as in the ABR simulation. `lost` counts incomplete pictures after repair. `baseLost` is the no-bulk result. The three `ref` columns come from today's ABR simulation for a single track, with its own framing and reference recovery. Other rows leave them zero.
* `busy` gives both senders 300 µs per ms, rotating against the producer clocks. Its last four columns show the signed change in p99 send and arrival times against independent direct sends beside today's video sender. The other cases leave them zero. Both `busy` and `small` use the existing 256 KiB socket model with a 16 ms reader pause once per second. `move` starts the new path at 1 s. `air` adds Wi-Fi contention and `cubic` starts an independent TCP download at 300 ms.

## Results and limits

These are the worst values across each group, in ms, except for file goodput which shows the **lowest** shares. A single row need not attain all of them. The file-free run is the delay reference.

| Model | Rows | Input added p99 | Sound added p99 | Picture added median / p99 | Stop max | Down / up |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Link grid | 1,080 | 0.930 | 0.956 | 0 / 5.153 | 0.092 | 77.6% / 88.7% |
| Busy CPU and small buffer | 36 | 0.929 | 0.956 | 0 / 1.264 | 0.783 | 77.8% / 89.3% |
| Small buffer | 36 | 0.929 | 0.956 | 0 / 2.001 | 0.090 | 86.2% / 89.7% |
| Address change | 36 | 1.822 | 0.956 | 0 / 2.467 | 0.090 | 85.9% / 87.2% |
| Wi-Fi | 36 | 0.929 | 3.810 | 1.545 / 8.595 | 0.083 | 24.6% / 89.7% |
| Competing download | 36 | 0.929 | 18.879 | 5.412 / 22.319 | 0.090 | 75.4% / 89.7% |
| 24 Mbit/s offer | 36 | 0.807 | 0.907 | 0 / 0 | 0.090 | 6.6% / 2.8% |

All 1,296 rows drained their picture queues. The longest gap between successful file deliveries was 181.263 ms. The worst p99 handoff to send was 0.769 ms for input and 0.449 ms for sound. The release gates remain open.

* Three of 1,080 grid rows exceeded 2 ms added picture p99. All three are two-way transfers with burst loss at 150 Mbit/s and a 20 ms queue. The download-only runs had zero added p99. The return path shifts feedback across controller decisions. At 60 fps, 60 ms RTT and four tracks, each track kept 18,750 instead of 18,367 kbit/s and two more frames survived, but p99 grew 5.153 ms. At 120 fps, 20 ms RTT and one track, the rate rose from 73,470 to 75,000 and p99 grew 2.625 ms. At 60 fps, 2 ms RTT and two tracks, retries rose from 111 to 114 and p99 grew 3.178 ms.
* Of the 360 one-track grid rows, two ran slower than today's controller by 82 kbit/s, 58 had more late pictures and none lost more after repair. In 56 of those 58 the RTT was 20 ms. At 120 fps that leaves just 3.33 ms after propagation, so sustaining a higher rate can cost late pictures. Across all 576 one-track rows, including the stress cases, 13 had lower rate, 190 more late pictures and 23 more losses. These counts overlap.
* Against today's direct producers on a busy CPU, input p99 send was unchanged and arrival up to 0.230 ms later. Sound p99 send was up to 0.010 ms later and arrival up to 8.743 ms later. In the worst sound case (150 Mbit/s, 120 fps, no random loss) the shared receiver dropped 245 packets, four of them sound. Its 256 KiB grant holds 119 page-sized packets in the model. A full 150 Mbit/s link delivers over 200 in a 16 ms pause. Today's sound has a separate buffer. Separate sockets and real CPU timing still need device tests.
* A saturated external Cubic flow can fill the router before the next feedback interval. Only these rows had router refusals, up to 573. Wi-Fi adds turn waits at the access point. Neither queue can be preempted by a local priority decision. Wi-Fi missed half of nominal residual capacity in 14 rows. In 24 other rows, the offered 24 Mbit/s itself was less than half of the remaining capacity.
