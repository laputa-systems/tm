# Rendering performance

Run the optimized benchmark suite with `make perf`, or use
`cargo bench --features render-bench --bench tm_performance`. It covers 80×24
with one and two panes, 120×40 with four panes, four-pane attached rendering
with unchanged cells, a one-cell update, and a synchronized bell, and rendering
an 80×24 copy-mode viewport after feeding 10,000 history rows. The fixtures use
deterministic terminal state and do not start shells.
The copy fixture sets up history, enters copy mode and moves the cursor before
timing starts. It does not measure copy entry or refresh under live output.

Every measured render must finish within 16 ms and serialize no more than
32 KiB. The benchmark uses 20 samples of 10 iterations each. To collect JSON
output, run:

```sh
cargo bench --features render-bench --bench tm_performance -- --format json
```

The attached-client PTY test also checks that output stops growing when pane
state is unchanged and that its pane scenario emits one full-screen clear.
Attached rendering suppresses byte-identical frames and waits for a render
revision, so stable serialization and idle wakeups are part of the contract.

## Production encoder boundary

The `render-bench` feature exposes the fixture from the same library used by
the binary. The fixture invokes `ServerState::prepare_attach_frame` and
`AttachEncoder::deliver`, including ANSI composition, the legacy parser/diff,
forced-sync and chrome comparison, effect fallback, and empty or duplicate
frame suppression. The full-frame cases request a clear on each sample; the
incremental cases prime the encoder once. The changed-cell and bell samples
include a synthetic pane-byte mutation or bell enqueue, respectively. They use
an in-memory target, not a socket or a tty. These figures exclude revision waits,
PTY ingest, lock contention and transport; they are not end-to-end latency
measurements.

TS1, Linux x86_64, four vCPUs, Rust nightly `5b7b37aef`: isolated `make perf`
completed in 0.45 s after build, with host readiness accepted before and after.
All fixtures stayed inside the 16 ms and 32 KiB budgets.

| Fixture | TS0 provisional median | TS1 production-path median | TS1 sample range |
| --- | ---: | ---: | ---: |
| 80×24, 1 pane | 45.13 µs | 69.01 µs | 68.07–74.1 µs |
| 80×24, 2 panes | 49.9 µs | 78.44 µs | 77.75–100.7 µs |
| 120×40, 4 panes | 120.4 µs | 206.7 µs | 205.7–221 µs |
| 120×40 unchanged attached delta, 4 panes | 305.3 µs | 337 µs | 334.6–346.1 µs |
| 120×40 changed attached delta, 4 panes | — | 340.5 µs | 336.3–353.7 µs |
| 120×40 synchronized bell, 4 panes | — | 279.3 µs | 277.4–358.1 µs |
| 80×24 copy viewport, 10,000 input rows | 66.4 µs | 92.23 µs | 91.2–99.97 µs |

The TS0 full-frame and copy rows did not measure the parser and encoder at all;
its delta row used a separate encoder. These columns are different measurement
boundaries, not an estimate of speedup or slowdown. Use paired runs of the
production workloads for TS2; do not use the TS0 delta as its target.

## TS2 candidate

The TS2 fixture calls the same typed snapshot recorder, compositor and
encoder as attach. It excludes PTY transport and lock contention, like TS1.
On Linux x86_64 (four vCPUs), five alternating optimized runs against
`b8229e7` (40 samples × 20 iterations each) gave the following medians of
run medians and their ranges in µs. Host readiness accepted the timed runs
before and after. The separate `make perf` run met the 16 ms / 32 KiB fixtures.

| Workload | TS1 median (range) | TS2 median (range) |
| --- | ---: | ---: |
| 80×24, 1 pane | 82.90 (76.24–100.60) | 62.59 (61.08–63.92) |
| 80×24, 2 panes | 97.90 (95.56–114.90) | 80.59 (76.98–83.15) |
| 120×40, 4 panes | 254.6 (252.1–354.9) | 249.1 (238.4–290.4) |
| Four-pane unchanged delta | 412.4 (406.5–546.9) | 230.9 (226.8–235.8) |
| Four-pane changed delta | 418.4 (413.7–422.2) | 235.4 (231.8–239.2) |
| Four-pane synchronized bell | 344.2 (342.3–357.2) | 236.3 (226.1–257.6) |
| Copy viewport, 10,000 input rows | 109.2 (108.8–115.3) | 90.89 (86.87–93.04) |

Before revising the encoder, the changed delta cost 44% less (1.78×). A separate
GDB profile recorded 45 stacks in the encoder and 16 in snapshot recording.
The earlier slow copy path allocated per-cell styles and reconstructed rows
through the parser's string API; borrowing row cells avoids that work.

Moving recorded cells instead of cloning them, omitting default pane tails
from snapshots, and limiting the retained baseline to each row's populated
prefix gave the following medians in a fresh five-pair run:

| Workload | TS1 (µs) | Revised TS2 (µs) |
| --- | ---: | ---: |
| One pane | 68.56 | 54.00 |
| Two panes | 79.02 | 63.78 |
| Four-pane full frame | 210.2 | 192.1 |
| Four-pane unchanged delta | 348.8 | 185.6 |
| Four-pane changed delta | 346.5 | 185.6 |
| Four-pane synchronized bell | 288.1 | 184.3 |
| Copy viewport | 90.21 | 74.68 |

This intermediate changed delta was 1.87× as fast (46.4% lower cost).
The readiness checks passed before and after these pairs and
`make perf`; the timing spread includes one slower run on each side.

After the resize-wrap correction, a separate GDB profile of the changed
delta put 56 of 70 stacks in composition, including 30 leaf samples in
cell fills and 16 in vector extension. Compose into row prefixes directly
instead of filling a dense grid, writing default tails, and compacting it
again. Default erasure truncates a row; styled blanks and cells beyond
an interior gap are still retained. The encoder still compares exact
cells and only advances its baseline after delivery.

The table below uses five alternating optimized runs per build (40 samples
× 20 iterations; medians of run medians, range in parentheses). TS1 is
`b8229e7`; the prior candidate includes the resize-wrap correction
(`6966af4`). Readiness checks passed before and after the run.

| Workload | TS1 (µs) | With resize-wrap fix (µs) | Row-prefix composition (µs) |
| --- | ---: | ---: | ---: |
| One pane | 84.11 (78.59–95.43) | 66.98 (64.52–103.8) | 26.09 (24.73–26.35) |
| Two panes | 99.92 (90.82–121.7) | 74.72 (73.30–82.76) | 40.22 (38.21–44.55) |
| Four-pane full frame | 261.4 (241.8–327.7) | 229.4 (221.8–233.0) | 93.19 (87.96–127.4) |
| Four-pane unchanged delta | 422.0 (390.9–522.0) | 216.0 (209.6–224.7) | 80.48 (71.92–112.9) |
| Four-pane changed delta | 439.8 (395.9–534.8) | 219.3 (212.9–247.8) | 89.81 (80.29–94.37) |
| Four-pane synchronized bell | 357.3 (329.4–451.5) | 219.8 (208.7–306.4) | 80.08 (77.57–118.9) |
| Copy viewport | 108.2 (102.6–133.0) | 89.02 (87.63–89.86) | 68.28 (64.85–104.4) |

The changed delta is **4.90× faster** (79.6% lower median cost); even
the slowest candidate run median was more than 4× faster than the
fastest TS1 run median. The separate `make perf` run met the existing
16 ms / 32 KiB assertions.

Five paired PTY runs per workload verified visible markers. The table lists
pooled input-to-marker p95 in ms, median terminal output bytes, and median sum
of server/client RSS high-water marks in KiB (not a simultaneous peak).
Typing and redraw have 100 samples per side; the other workloads have five.

| Workload (panes/clients) | p95 TS1 → TS2 | Output bytes | RSS high-water sum |
| --- | ---: | ---: | ---: |
| Typing (4/1) | 16.690 → 16.741 | 8,252 → 2,060 | 7,940 → 8,176 |
| Copy (1/1) | 32.748 → 33.095 | 16,245 → 2,894 | 46,596 → 47,248 |
| Noisy (4/1) | 296.718 → 253.488 | 43,816 → 23,543 | 28,668 → 29,436 |
| Typing (1/1) | 16.866 → 16.885 | 4,400 → 860 | 7,608 → 7,776 |
| Typing (1/2) | 16.779 → 18.820 | 8,347 → 1,505 | 11,380 → 11,784 |
| Typing (1/4) | 16.705 → 17.113 | 16,392 → 3,053 | 18,940 → 19,740 |
| Typing (4/1, grid sweep) | 16.753 → 21.271 | 8,252 → 2,060 | 7,900 → 8,216 |
| Typing (4/2) | 19.647 → 16.806 | 16,006 → 3,605 | 11,704 → 12,612 |
| Typing (4/4) | 20.498 → 17.210 | 31,680 → 7,622 | 19,224 → 20,868 |
| Typing (16/1) | 17.852 → 17.109 | 13,282 → 4,221 | 8,988 → 9,244 |
| Typing (16/2) | 17.091 → 19.225 | 26,224 → 7,878 | 12,516 → 13,124 |
| Typing (16/4) | 17.919 → 16.785 | 52,278 → 16,038 | 19,752 → 21,556 |
| Full-screen application redraw (1/1) | 19.214 → 24.184 | 9,370 → 5,140 | 7,744 → 7,936 |
| Reconnect (1/1) | 1.398 → 8.227 | 4,095 → 815 | 7,340 → 7,608 |

Typing medians stay between 16.2 and 16.4 ms in both builds. Noisy control
p95 was 8.570 → 5.357 ms; detached injection-to-capture p95 was
5.148 → 3.343 ms. Copy retained RSS was 46,508 → 47,248 KiB and combined
copy CPU time was four Linux ticks on each side. These samples do not
qualify the regression limit: high-water sums exceed 5% in some multi-client
cases, and redraw and reconnect tails need more evidence. Terminal output
counts cover the PTY readers, not the render socket; CPU ticks are too coarse
for short interaction samples.

After revising the encoder, five fresh alternating PTY pairs put typing
p95 within 3.6% across the pane/client sweep. The revised copy, noisy,
redraw and reconnect p95 values were 32.717 → 33.068, 270.401 → 281.034,
16.897 → 16.813, and 1.249 → 1.235 ms, respectively. Copy, noisy and
reconnect still have only five observations per side.

For peak memory, eight alternating pairs per configuration sampled the
server and all attached clients together throughout typing, reading
`/proc/<pid>/smaps_rollup` in one sweep about every 2 ms. The peak of these
sums is distinct from a sum of process high-water marks. Sweeps are
sequential (worst observed 17.1 ms), so this measures sampled peaks, not
an exact cgroup high-water mark. Cgroup creation was unavailable.

| Panes/clients | TS1 RSS KiB (range) | Revised TS2 RSS KiB (range) |
| --- | ---: | ---: |
| 4/1 | 8,486 (7,936–8,896) | 8,278 (7,668–8,600) |
| 4/2 | 12,162 (11,676–12,644) | 12,288 (11,600–12,628) |
| 4/4 | 19,472 (19,100–20,404) | 19,608 (19,164–19,976) |
| 16/1 | 8,902 (8,632–12,732) | 9,686 (8,568–11,468) |
| 16/2 | 12,556 (12,180–16,408) | 14,116 (12,232–15,864) |
| 16/4 | 20,272 (19,480–23,548) | 21,280 (19,844–23,220) |

Before omitting snapshot tails, the 4/4 RSS ranges did not overlap
(19,612–20,216 vs. 21,012–21,940 KiB, +6.9% at the median), and PSS
also increased. Afterward 4/4 sampled RSS is up only 0.7% and PSS 3.2%,
both within the baseline spread. The 16-pane ranges overlapped, but PSS
increases warranted a controlled rerun.

With row-prefix composition, 12 alternating pairs at 120×40 waited for
all 15 secondary pane markers before attaching and for each client to
receive each of 20 typed responses. A sampler read daemon and client
`smaps_rollup` in each sweep, with 120 or more sweeps per run; median
run-p95 sweep duration was 0.36 ms (worst sweep 7.85 ms).

| 16 panes, clients | TS1 sampled peak RSS KiB | TS2 sampled peak RSS KiB | TS1 sampled peak PSS KiB | TS2 sampled peak PSS KiB |
| --- | ---: | ---: | ---: | ---: |
| 1 | 8,972 (8,656–9,232) | 8,508 (8,412–9,524) | 4,431 (4,131–4,695) | 3,958 (3,887–4,987) |
| 2 | 12,426 (12,252–12,788) | 12,146 (12,112–13,436) | 5,078.5 (4,999–5,470) | 4,902.5 (4,855–6,046) |
| 4 | 19,846 (19,464–20,500) | 19,630 (19,508–19,996) | 6,971.5 (6,651–7,682) | 6,814.5 (6,776–7,406) |

The medians are lower at all three client counts. One two-client pair
exceeded the TS1 range in both metrics; no other two-client pair rose
more than 5%, and no four-client pair did so. This does not reproduce
the earlier multi-client regression. Input-to-all-clients p95 was
16.86 → 16.64, 16.72 → 16.65, and 16.66 → 16.61 ms respectively.

**Needs environment:** macOS arm64 and Linux arm64 performance, and
unprivileged low-overhead Linux lock timing (this host denies perf events and
tracefs access). The candidate is not promoted.

## TS7 qualification

The Linux x86_64 run used Ubuntu 22.04.5 (6.8.0-1060-aws, four vCPUs),
Rust nightly `5b7b37aef`, and native optimized builds. The executable
candidate was TS6 merge `d5ae7c9`. The render comparison used corrected
TS1 baseline `b8229e7`; the inactive-stream comparison used pre-observation
TS5 `4d4a61d`. The host readiness preflight and postflight accepted the
reported timed runs. No history limit was reduced on either side of the TUI
comparison.

Five alternating pairs of the production-encoder fixtures (40 samples of
20 iterations per run) gave these medians of run medians and ranges in µs:

| Fixture | TS1 | TS6 |
| --- | ---: | ---: |
| 80×24, one pane | 68.26 (68.18–68.57) | 21.61 (21.40–21.95) |
| 80×24, two panes | 78.78 (78.45–79.23) | 34.21 (34.17–34.30) |
| 120×40, four panes | 207.4 (207.1–209.8) | 79.54 (76.15–79.87) |
| Four-pane unchanged delta | 341.1 (339.1–343.0) | 66.35 (65.14–67.21) |
| Four-pane changed delta | 342.2 (338.7–347.5) | 69.38 (68.69–69.53) |
| Four-pane synchronized bell | 285.3 (280.8–287.7) | 66.49 (65.52–67.83) |
| Copy viewport, 10,000 input rows | 89.99 (88.90–91.00) | 54.51 (54.25–54.79) |

The changed-frame encoder is **4.93× faster** (80% lower median cost),
clearing the 2× target and 25% minimum at that boundary. The baseline
reparses its composed frame; typed composition eliminates that work. Earlier
separate profiling located the encoder as the limiter at this boundary.
This is not a 4.93× improvement in the PTY input-to-screen path.

### Unobserved panes

Five alternating PTY pairs per row compared TS5 with TS6. The latency column
is pooled p95 (100 samples per side for typing/redraw, five otherwise).
Bytes are client terminal egress, not internal socket traffic; RSS is the
median sum of process high-water marks in KiB, not a simultaneous peak.
Process work is the median sum of daemon and client Linux CPU ticks (100 Hz),
including startup; the instrumentation cannot resolve sub-tick work.

| Workload (panes/clients) | p95 ms | PTY bytes | RSS KiB | CPU ticks |
| --- | ---: | ---: | ---: | ---: |
| Typing (1/1) | 16.50 → 16.72 | 860 → 860 | 7,120 → 7,284 | 0 → 0 |
| Typing (1/2) | 16.49 → 16.59 | 1,548 → 1,591 | 10,164 → 10,480 | 0 → 0 |
| Typing (1/4) | 16.49 → 16.49 | 3,182 → 3,182 | 16,356 → 16,816 | 0 → 0 |
| Typing (4/1) | 16.60 → 16.63 | 2,060 → 2,060 | 7,480 → 7,560 | 0 → 0 |
| Typing (4/2) | 16.51 → 16.60 | 3,605 → 3,605 | 10,784 → 11,172 | 0 → 0 |
| Typing (4/4) | 16.59 → 16.70 | 7,725 → 7,622 | 17,688 → 18,080 | 1 → 1 |
| Typing (16/1) | 16.71 → 16.67 | 4,221 → 4,221 | 8,292 → 8,440 | 2 → 2 |
| Typing (16/2) | 16.65 → 16.75 | 7,878 → 8,019 | 11,904 → 12,348 | 2 → 2 |
| Typing (16/4) | 16.61 → 16.64 | 15,756 → 16,038 | 19,404 → 19,776 | 3 → 3 |
| Full-screen redraw (1/1) | 16.58 → 16.71 | 5,140 → 5,140 | 7,464 → 7,652 | 0 → 0 |
| Reconnect (1/1) | 1.31 → 1.29 | 810 → 810 | 7,088 → 7,308 | 0 → 0 |
| Quiet copy, 10,000 rows (1/1) | 32.90 → 32.82 | 2,861 → 2,861 | 10,532 → 10,704 | 2 → 2 |
| Noisy output (4/1) | 259.05 → 274.58 | 21,985 → 24,928 | 11,748 → 11,992 | 24 → 24 |

The noisy latency medians were 228.18 → 258.22 ms, with overlapping ranges
(210.51–259.05 → 211.83–274.58 ms) and control p95 of 2.09 → 2.71 ms.
This sample does not establish a reproducible regression or rule one out.
Detached injection-to-capture p95 was 2.88 → 2.79 ms. A separate five-pair
TS1 comparison gave 1.38 → 2.02 ms reconnect p95 (the largest of five
observations); the candidate was faster in four pairs. At 16 panes/four
clients that comparison gave typing p95 16.72 → 16.53 ms, 51,768 → 15,615
median terminal bytes and 5 → 3 combined CPU ticks.

The controlled 16-pane run used 12 alternating pairs per client count,
waited for every pane and every client marker, and sampled aggregated
`smaps_rollup`. Medians of sampled peaks (KiB) and the ranges:

| Clients | Peak RSS TS5 → TS6 | Peak PSS TS5 → TS6 |
| --- | ---: | ---: |
| 1 | 8,250 (8,088–8,596) → 8,436 (8,252–9,452) | 3,750 (3,620–4,096) → 3,806 (3,692–4,772) |
| 2 | 11,964 (11,828–12,472) → 12,272 (12,044–12,516) | 4,687 (4,612–5,313) → 4,740.5 (4,705–5,061) |
| 4 | 19,342 (19,124–19,592) → 19,832 (19,604–20,140) | 6,560 (6,471–6,790) → 6,668 (6,589–6,971) |

No median rose above 2.6%; retained medians were the same as the sampled
peak medians. All-client typing p95 was 16.73 → 16.65, 16.70 → 16.68,
and 16.60 → 16.64 ms; all clients received the same number of bytes.

### Observation costs and losses

Five alternating pairs used the same detached producer with and without
the actual optimized `observe_pane` consumer. The 40×8 fixture populates
10,000 history rows and verifies the oldest retained marker before
measurement. A local relay counts actual socket bytes. Its overhead and
the example's per-record summary are included in elapsed time; neither is
included in daemon-plus-replica CPU ticks. Reported aggregate peak RSS is
the sum of process high-water marks; retained RSS is read after the marker.

| Burst | Complete observations | Marker ms median (range), no observer → observed | Control ms median | Combined CPU ticks median | Peak RSS KiB median |
| --- | ---: | ---: | ---: | ---: | ---: |
| 100 rows | 5/5 | 2.92 (2.62–2.98) → 3.22 (2.96–3.65) | 1.01 → 1.09 | 0 → 0 | 6,556 → 11,384 |
| 100,000 rows | 3/5 | 252.33 (239.17–256.13) → 223.70 (209.34–262.62) | 1.02 → 1.03 | 20 → 26 | 7,172 → 15,264 |

Observed high-volume medians describe **completions only**: two runs
terminated `Lagged`, while the producer still reached the canonical marker
in 231.56 and 236.23 ms. This is not a speedup. Successful 100,000-row runs
sent a median 1,452,010 live bytes (1,331,214–1,488,948), versus 24,928
median PTY egress bytes in the separate four-pane attached-output test
above. They represent different terminal surfaces, not an interchangeable
transport. The 100-row stream sent 1,278 median live bytes, plus a 371,931-byte
bootstrap and 23 request bytes. Bootstrap cost was 7.25 ms median
(7.13–8.01). On the 100-row runs the raw socket resume fence took 0.135 ms
median and delivery through the final marker 0.155 ms; this does not time
rebuilding or applying the suffix in a reference consumer. Retained RSS
medians were 6,556 → 11,372 KiB and 7,172 → 15,264 KiB respectively.

Reproduce with the [isolation wrapper](testing.md#terminal-stream-qualification),
using the release-profile binaries built from the three revisions above:

```sh
isolated cargo build --locked --release --bin tm --example observe_pane
isolated python3 benches/qualification_tui.py "$TS5_BIN" target/release/tm 5 extended
isolated python3 benches/qualification_tui.py "$TS5_BIN" target/release/tm 5
isolated python3 benches/qualification_tui.py "$TS5_BIN" target/release/tm 12 memory16
isolated python3 benches/qualification_tui.py "$TS1_BIN" target/release/tm 5 extended
isolated python3 benches/qualification_stream.py target/release/tm target/release/examples/observe_pane --pairs 5
```

### Follow-up qualification

The follow-up used the same optimized TS5 baseline against the TS6 merge
for the first batch and against the build with the TMUX-82 format fix for
the second. Host preflight and postflight accepted both noisy runs. Across
21 and 31 interleaved pairs,
nearest-rank p95 was 262.02 → 328.83 ms and 482.81 → 530.59 ms respectively.
Pooling the 52 pairs gave p95 **471.22 → 481.14 ms (+2.1%)** and median
244.31 → 244.99 ms, with ranges of 221.40–533.67 and 223.22–554.72 ms.
The paired bootstrap interval for the pooled p95 change (10,000 resamples)
was roughly −20% to +59%. The tail varies between runs on both builds. This
does not establish a reproducible increase beyond 5% or prove that the
underlying effect is below 5%. Combined CPU medians were 23 → 24 ticks,
terminal egress 23,932 → 23,890 bytes, and summed RSS high-water marks
11,764 → 12,020 KiB. The workload includes the PTY producer, terminal
ingest, and waiting for the throttled attached display; it does not isolate
per-byte parser cost.

Concurrent ordinary copy used a separate detached producer in the same
daemon. The driver verified all 10,000 history rows, waited for the attached
copy view, released the producer through a FIFO and checked that the
producer was still active when the attached client rendered the oldest
marker. Across five pairs, the copy-to-marker median was **28.26 → 29.28 ms**
(27.80–30.15 → 28.45–34.05), terminal egress 2,897 → 2,896 bytes, aggregate
daemon/client CPU 22 → 21 ticks, and summed RSS high-water marks
15,292 → 15,476 KiB. This is not cross-pane `copy-mode -s`: that separate
fixture exposed a baseline viewport bug tracked as TMUX-84.

The documented stream contract is to evict observers beyond the 1 MiB
live allowance, not to keep up with every burst rate. Five pairs per target
used 100,000 paced rows. The following is completion throughput from input to
the observed and canonical final marker, not a peak capacity prediction:

| Target rows/s | Observed rows/s median (range) | Completions | Median live bytes |
| ---: | ---: | ---: | ---: |
| 50,000 | 49,647 (49,155–49,658) | 5/5 | 918,502 |
| 100,000 | 98,499 (97,559–98,625) | 5/5 | 913,810 |
| 200,000 | 194,097 (189,898–194,414) | 5/5 | 911,234 |
| 400,000 | 373,604 (306,059–375,750) | 5/5 | 908,474 |

At the fastest tested loss-free pace, median completion rates were 372,776
rows/s unobserved and 373,604 observed, and aggregate CPU was 6 → 12 ticks.
The paced writer yields between batches; this result does not overturn the
two `Lagged` results for the unpaced burst, or demonstrate sustained rates
beyond the measured 100,000 rows.

Reference replay reused the actual bootstrapped replica, requested its
retained cursor after a populated suffix, and compared the final replica
summary with the canonical capture. Five runs per suffix, medians and ranges:

| Suffix | Resume fence ms | Fence request through applied final marker ms | Median records applied |
| ---: | ---: | ---: | ---: |
| 100 rows | 0.121 (0.119–0.138) | 0.228 (0.221–0.317) | 9 |
| 10,000 rows | 0.156 (0.135–0.291) | 14.926 (11.817–21.552) | 2,524 |

The applied interval includes the socket exchange, decoding, terminal
replay, and the example's summary after each record. Replay did not take
a new checkpoint or silently skip to the current state.

Separately instrumented optimized daemons timed topology-lock sections
from after acquisition to just before release (attach snapshots time only
the snapshot work after condition-variable waits). Recording to CSV occurred
after dropping the guard; these are lock sections, not lock acquisition
latencies or uninstrumented end-to-end timings. Six noisy runs per binary
and five resumed runs per suffix on TS6 gave the following samples:

| Section | TS5 samples | TS5 median / p95 / max µs | TS6 samples | TS6 median / p95 / max µs |
| --- | ---: | ---: | ---: | ---: |
| Noisy PTY ingest | 118,437 | 5.07 / 10.58 / 2,466 | 114,279 | 5.11 / 11.63 / 3,185 |
| Noisy attach snapshot | 99 | 63.55 / 81.00 / 90.92 | 94 | 60.37 / 81.50 / 117.30 |
| Noisy control dispatch | 54 | 62.03 / 634.43 / 995.13 | 54 | 60.82 / 682.34 / 698.19 |
| Observer fresh checkpoint cut | — | — | 10 | 618.45 / 677.30 / 677.30 |
| Observer retained-cursor admission | — | — | 10 | 4.37 / 10.14 / 10.14 |

The noisy control-dispatch samples include fixture setup commands, not just
the read-only control probe. Ingest samples are per read; their count and
size vary with PTY scheduling. The ingest tail was higher on the instrumented
TS6 run, but these samples do not attribute the uninstrumented latency
variation to a particular code change.

```sh
isolated cargo build --locked --release --bin tm --example observe_pane --example qualification_resume
isolated python3 benches/qualification_tui.py "$TS5_BIN" target/release/tm 21 noisy
isolated python3 benches/qualification_tui.py "$TS5_BIN" target/release/tm 31 noisy
isolated python3 benches/qualification_tui.py "$TS5_BIN" target/release/tm 5 copy-output
isolated python3 benches/qualification_stream.py target/release/tm target/release/examples/observe_pane --pairs 5 --rates 50000 100000 200000 400000
isolated python3 benches/qualification_stream.py target/release/tm target/release/examples/observe_pane --pairs 5 --resume-client target/release/examples/qualification_resume
```

To reproduce the lock probe, use disposable worktrees at `4d4a61d` and
`d5ae7c9`. Apply `benches/qualification_topology.patch` in each with
`git apply` (on TS5 include only `--include=src/server.rs`). Build each
with `isolated cargo build --locked --release --bin tm`, then run the noisy
driver with that binary in both slots and three pairs. Use five
`--resume-client` pairs with the instrumented TS6 daemon. For each
invocation, set `TM_QUALIFY_TOPOLOGY` to a new absolute CSV path. The probe
is not compiled into the normal binaries.

Observer coexistence with an attached TUI and nonreader teardown are
correctness tests, not performance measurements here. **Needs environment:**
native arm64 gates (see [roadmap Status](roadmap.md#ts7-host-gates)).

## Benchmark boundary before TS1

- `ServerState::render_session_with_clear` is shared: it composes ANSI, updates
  client focus/modes and chrome bookkeeping, and consumes messages, clipboard
  writes, and bells. The full-frame benchmarks time this compositor through
  `RenderBenchmark::render_frame` with a synthetic client and no queued effects.
- `attach_client` waits for revisions and a 16 ms render cadence, selects
  clear/repaint under the state lock, and tracks size and forced sync/chrome
  revisions. Outside the lock it reparses the ANSI frame, computes screen
  differences, preserves full frames carrying OSC/DCS/BEL, and brackets deltas
  for sync on chrome changes. It suppresses empty or byte-identical
  output before encoding the socket message. The client then writes it to the
  tty.
- `RenderBenchmark::render_delta_frame` primes its own parser and repeats
  composition, reparsing and screen diff on an unchanged fixture. It omits
  revision scheduling, resize, raw effect preservation, incremental sync
  bracketing, identical-frame suppression and transport/tty I/O. A small or
  empty delta is not an end-to-end latency or wire-size measurement.

The numbers below are provisional; use the production encoder boundary, not
this duplicated path, for TS2 comparisons.

Measured on 2026-12-02 at `0985f54` (Linux x86_64, 4 vCPUs, pinned Rust nightly
`5b7b37aef`), with `make perf` through the [isolation prefix](testing.md#isolation).
`perf-gate-ready` accepted the host before and after the warm measurement.

| Fixture | Median | Observed sample range |
| --- | ---: | ---: |
| 80×24, 1 pane | 45.13 µs | 44.46–58.34 µs |
| 80×24, 2 panes | 49.9 µs | 49.32–60.15 µs |
| 120×40, 4 panes | 120.4 µs | 120.1–146.9 µs |
| 120×40 delta, 4 panes | 305.3 µs | 302.9–355.5 µs |
| 80×24 copy viewport, 10,000 input rows | 66.4 µs | 65.26–80.81 µs |

## Historical measurements

Measured 2026-11-06 on the x86_64 Linux host with the pinned toolchain,
interleaved four times each against `d171bbd`; medians of the four run
medians:

| Fixture | Candidate median | Baseline median |
| --- | --- | --- |
| 80×24, 1 pane | 38.8 µs | 37.1 µs |
| 80×24, 2 panes | 51.4 µs | 48.5 µs |
| 120×40, 4 panes | 129.6 µs | 126.6 µs |
| 120×40 delta, 4 panes | 393.7 µs | 392.3 µs |

All medians stayed inside the observed spread; the full-width status row
accounts for the small full-render increase. `tests/tmux_liveness.rs`
covers blocked helpers, nonreading pipes, nonreading panes, ordered input,
and a stalled attached client; `tests/tmux_apps.rs` covers resize, detach,
reattach, and idle silence.
