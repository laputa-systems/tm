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
