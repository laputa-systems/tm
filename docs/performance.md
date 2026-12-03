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

The changed delta is 1.87× as fast (46.4% lower cost); it still misses
the 2× target. The readiness checks passed before and after these pairs and
`make perf`; the timing spread includes one slower run on each side.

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
both within the baseline spread. The 16-pane ranges overlap, but the
median 16/2 and 16/4 PSS increases are large enough to warrant more
controlled runs; these layouts are not qualified.

**Needs environment:** macOS arm64 and Linux arm64 performance, and
unprivileged low-overhead Linux lock timing (this host denies perf events and
tracefs access). The candidate is not promoted.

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
