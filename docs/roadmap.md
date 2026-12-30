# Roadmap

This is the single plan for this repository: all current and future work, and the handoff for resuming it. Campaigns are sections below, and their items interleave in **Sequence**. "Resume the roadmap" means continue from **Status**.

## Status

- **Campaign state:** TS0–TS6 have shipped. TS7 adds qualification evidence and fixes the TMUX-82 musl release blocker. Native macOS arm64 release qualification passed. Final campaign qualification is **incomplete**: the native Linux x86_64 full and dist gates are blocked by TMUX-80, native Linux arm64 gates are unverified on TS7, and the noisy-output tail remains inconclusive. Verified slices remain usable.
- **TS4 merged:** [PR #56](https://github.com/laputa-systems/tm/pull/56) merged at `2b738d1de7212ed5a8818a47066d8dd0427711d6`. Exact callback-free checkpoints replaced raw replay for frozen copy views and linked/grouped windows (TMUX-71). Frozen-copy resize clears the selection and preserves the logical cursor, matching tmux 3.8. The alternate rendering oracle is test-only.
- **TS5 merged:** [PR #57](https://github.com/laputa-systems/tm/pull/57) merged at `4d4a61dd394f47ec52507ab5d8e134bf5aa02613`; Linux arm64, macOS and lint passed on main. TS5 captures immutable row-shared checkpoints and sequences physical reads and terminal controls with lazy, bounded journals. The existing saturated `pipe-pane` policy is unchanged by TS6; lossless buffering and pipe lifecycle parity remain TMUX-81.
- **TS6 merged:** [PR #58](https://github.com/laputa-systems/tm/pull/58) merged at `d5ae7c9bf860c35b2c9e8983a62f0b264227de2c`. `ObservePaneV1` and the `observe_pane` reference consumer use a local read-only socket (preamble `0x544d000f`, checkpoint schema 1). The 64 MiB replica ceiling includes full fork overlap and scratch. The consumer keeps the newest history that fits, and snapshot/resize/history-policy messages announce its limit; only visible geometry that cannot fit terminates for budget. Resume, lag, pane removal and shutdown stay distinct. Daemon limits: 32 observers, 4 MiB journal per pane, 1 MiB live backlog per observer, 32 MiB encoded snapshot, 128 MiB aggregate reserved. See the [stream design](terminal-stream-design.md#resource-bounds-and-slow-consumers).
- **TS7 correctness evidence:** See [the adversarial matrix](testing.md#terminal-stream-qualification). Linux x86_64: 169 library tests, 13 real-socket stream tests, five protocol-version tests (one ignored helper), and standalone vt100 groups of five and two passed. The stream matrix covers shared reset/clear/history/resize commands through subsequent output and respawn, and progress in a second pane while a nonreader is evicted. No human TUI verification was performed.
- **TS7 paired performance:** See [workloads, measurements and limitations](performance.md#ts7-qualification). The corrected four-pane encoder improved from 342.2 to 69.38 µs (4.93×); 16-pane zero-observer median sampled RSS/PSS increases stayed below 2.6%. Across 52 noisy pairs, pooled p95 was 471.22 → 481.14 ms (+2.1%) with wide between-run variation: no >5% regression established, nor a conclusive pass. Concurrent ordinary copy under a separate producer in the same daemon measured 28.26 → 29.28 ms median and verified all 10,000 history rows; cross-pane copy scrolling is TMUX-84. The reference observer completed five of five paced 100,000-row runs at 373,604 rows/s median; two unpaced runs terminated `Lagged` under the documented bounded contract. Reference resume through final-marker replay took 0.228 ms for 100 rows and 14.926 ms for 10,000 rows (medians). The separate topology instrumentation measured median TS6 holds of 5.11 µs for noisy ingest, 60.37 µs for attach snapshots, 618.45 µs for fresh observation admission and 4.37 µs for retained-cursor admission.
- **TS5 gates:** The library's 160 tests include exact checkpoint-plus-suffix continuation, a barrier at a blocked checkpoint writer, control and incarnation fences, tiny-limit admission, eviction and cancellation, and release of reservations held by retired snapshots and pinned deliveries. The vendored vt100 groups passed 5 and 2 tests. The earlier isolated full gate hit TMUX-80; the same signal-mask assertion reproduces with the base binary. Revised liveness, lifecycle, copy-cell, parity and lint checks passed, with TMUX-80 filtered only from the focused run. Quiet-host `make perf` met the frame budgets with both host checks green (four-pane changed delta 72.83 µs, copy viewport 53.63 µs median).
- **TS5 memory:** With zero observers, the daemon allocates no journal or reservation counters, and the inline PTY sequencer shares the existing master allocation. Row backing now uses one allocation instead of two (allocation probe at 120 columns: 3,856 versus 3,880 requested backing bytes, excluding row handles). Twelve alternating optimized pairs per client count used 16 ready panes and waited for markers on every attached client. Revised same-sweep daemon-plus-client peak RSS/PSS medians (KiB), base → candidate: one client `8450/3899.5 → 8214/3709.5`; two `12050/4816 → 11882/4667.5`; four `19610/6766.5 → 19190/6562.5`. These are sampled, not exact peaks. Both medians fell at every client count; there was no individual pair above +5% at two clients, where the earlier PSS median had risen 7.3%. Stream reservation tests are separate from this zero-observer measurement.
- **TS1 gate:** parent `8675672051804cc074000c7507200bdfeafb041f`, candidate on `devin/ts1-render-split`. Using the isolation prefix below, `cargo test --no-fail-fast --lib --test attached_client_pty --test tmux_notifications --test tmux_terminal_modes --test tmux_input --test tmux_paste --test tmux_copy_cells --test tmux_targeting --test protocol_version --test parity_contract -- --test-threads=4` produced 200 passes in the library and eight integration suites. The combined run's `protocol_version` process exited on SIGTERM; an isolated retry passed all five tests with one ignored helper. An earlier run of the gate failed two fragmented paste tests; they passed the final focused run, with the intermittent failure not explained. `make lint` passed (15.54 s including the build lock wait); `make perf` passed (0.45 s warm). See the [corrected production-path baseline](performance.md#production-encoder-boundary) for fixture results and the difference from TS0's measurement boundary.
- **Baseline:** `0985f54296e31aa43e9e8cff6d87eafe60a5fe10`, 2026-12-02, Ubuntu 22.04 x86_64 (kernel 6.8, 4 vCPUs), Rust nightly `5b7b37aef`. The isolated reference installer verified the pinned tmux 3.8 tarball and built with `--enable-utf8proc --disable-jemalloc` (libevent 2.1.12-stable, utf8proc 2.5.0 via pkg-config, ncurses 6.3). Use the [isolation prefix](testing.md#isolation) for each command below.
- **TS0 gates:** `make parity` passed all 60 cases (35.86 s), including the existing resize/reflow, margin-wrap, history-trim and erased-cell exceptions (the latter also checked by `make test`). `make lint` passed (18.47 s cold, under 1 s warm); `make perf` passed the provisional fixture budgets (0.25 s warm). See the [UX evidence and mutation inventory](terminal-stream-design.md#existing-ux-evidence).
- **Open full gate (TMUX-80):** `make test` stopped after 112.79 s at `tmux_liveness::pane_programs_start_with_default_signal_dispositions`: `SigIgn` was `0000000080000000`, expected `0000000000000000`. An isolated `strace -f -e trace=execve,rt_sigaction` of the failing test shows its launcher child setting kernel signal 32 to `SIG_IGN` before the first `execve(tm)`; the daemon/pane path restores SIGPIPE but carries that ignored disposition into `sed`. A direct private-socket launch outside the Rust test harness gave the zero mask. Focused observations and the suites after the failing binary passed separately; no assertion was weakened. Supported-host CI and final platform qualification remain open.
- **Reproduced known gaps:** at a 60×12 attach to an 80×24 two-window session, tm shrank both windows to 60×11; tmux 3.8 left the hidden window at 80×24 (TMUX-34). After client SIGKILL, only the reference restored termios and emitted alternate-screen exit (TMUX-33). Generated histories retain the other documented geometry exclusions.
- **Parked branches:** none recorded for an active roadmap item.
- **Resume TS7:** Close the outstanding native release gates and fill the measured performance gaps before claiming final qualification. Neither a GUI nor remote observation is required.

### TS7 host gates

Use the [isolation wrapper](testing.md#terminal-stream-qualification) for the
commands below. The candidate adds the TMUX-82 fix, tests and measurement
drivers to the TS6 merge above. A main CI result is not an exact-head TS7
result. Post-merge main checks on `d5ae7c9`: 3 passed, 0 failed, 0 pending.

| Native host | `make test` | `make parity` | `make lint` | `make perf` | `make qualify` |
| --- | --- | --- | --- | --- | --- |
| Linux x86_64 (Ubuntu 22.04.5, kernel 6.8.0-1060-aws, 4 vCPUs) | Failed TMUX-80: `SigIgn` `0000000080000000` vs `0000000000000000`. | Passed 60 against pinned tmux 3.8 with existing exclusions. | Passed with warnings denied. | Passed 16 ms / 32 KiB fixtures; changed delta 69.64 µs, copy viewport 54.59 µs median. | `isolated make qualify TARGET=x86_64-unknown-linux-musl` built a stripped static PIE. The new trailing-percent test and the unchanged reference comparison passed against it, closing TMUX-82. The only failing test target was TMUX-80 (`SigIgn` `0000000180000000` vs zero); the subsequent parity recipe was not entered. |
| Linux arm64 (CI `ubuntu-26.04-arm`) | Passed on TS6 merge; **Needs environment:** `isolated make test` on TS7 head. | Passed on TS6 merge; **Needs environment:** `isolated make parity` on TS7 head. | Passed on TS6 merge; **Needs environment:** `isolated make lint` on TS7 head. | **Needs environment:** `isolated make perf` on a quiet native runner. | **Needs environment:** `isolated make qualify TARGET=aarch64-unknown-linux-musl` with the pinned musl toolchain and reference. |
| macOS 26.6.2 arm64 (25G83) | Passed on TS6 merge; not rerun separately from the dist suite below. | Passed on TS6 merge; not rerun separately from dist parity below. | **Needs environment:** `isolated make lint` on the native runner. | **Needs environment:** `isolated make perf` on a quiet native runner. | Passed at `6ba6e3273e8d178eb9484bc73b6716ad35eba531`: full suite 562 passed, 0 failed, 1 ignored; parity against pinned tmux 3.8: 60 passed, 0 failed, 0 ignored. |

On macOS, with `WRAPPER` set to the pinned `kache` executable, the passing
command was `isolated env RUSTC_WRAPPER="$WRAPPER" CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=2 make qualify TARGET=aarch64-apple-darwin`.
One earlier run with `RUST_TEST_THREADS=4` failed in `tmux_cli_flags`:
`new-session` returned `Device not configured (os error 6)` while setting up
the `list-panes` fixture, and `respawn-pane -k -t S:1.1` exited 0 in tm and 1
in tmux. Both cases passed in a focused rerun at four threads and in the full
run at two threads. The causes of the first failures were not established.

The test/parity/lint CI gaps require the TS7 branch's own PR run; the existing
CI and release workflows do not run the missing per-platform qualification
commands. The local dist artifact is
`target/x86_64-unknown-linux-musl/dist/tm`,
SHA-256 `64502e86207404c4e27ffe872e72cfa37fe90f256b4e365aad7746dc00abb5f4`,
built with Rust nightly `5b7b37aef`. Running
`isolated env TM_BIN="$PWD/target/x86_64-unknown-linux-musl/dist/tm" make parity`
separately passed all 60 cases.

## Sequence

Execute TS0 → TS1 → TS2 → TS3 → TS4 → TS5 → TS6 → TS7. These are bounded
implementation slices, not separate research campaigns. Complete and verify a
slice before advancing. Do not skip to pane streaming while TUI equivalence,
complete checkpoint state, or memory ownership is unresolved.

| Slice | Deliverable | Depends on |
| --- | --- | --- |
| TS0 | Current baseline, corrected benchmark boundary, executable UX fixtures | none |
| TS1 | Display-state/effect separation and shared production encoder | TS0 |
| TS2 | Direct composed-cell deltas; measured improvement for the default TUI | TS1 |
| TS3 | Semantic pane-terminal model and direct live history consumers | TS2 |
| TS4 | Exact terminal checkpoint, continuation proof and replay retirement | TS3 |
| TS5 | Bounded immutable snapshot cut and ordered pane journal | TS4 |
| TS6 | Read-only pane protocol plus real headless replica consumer | TS5 |
| TS7 | Adversarial lifecycle, performance and supported-platform qualification | TS6 |

## TS — Preserve the TUI, separate terminal state from presentation

**Owner decision:** adopt the full-PTY-stream boundary for emulator-aware
observers while improving the existing tm interface. Keep daemon authority for
PTYs, terminal queries, history/capture and current sizing. Ship direct TUI
composition and a proven bounded stream lane; do not replace tm with a GUI,
forward raw pane escapes into its outer terminal, or change its prefix/copy UX.
The normative architecture, protocol, limits, test matrix and source research
are in [Terminal state, rendering, and pane streams](terminal-stream-design.md).

### Unattended execution contract

- Continue through ready slices without asking for routine implementation
  approval. The design authorizes the named refactors and narrow pinned Rust
  engine patches. Make small independently reviewable commits to this repo;
  preserve unrelated work and never force-push a shared branch.
- Before each slice, inspect current source and Status; another agent may have
  advanced the branch. Record the exact parent/candidate revision and commands
  used for acceptance. Update Status with accepted work, evidence, blockers and
  the next concrete action after every accepted slice. Do not create a second
  handoff log or rewrite a plan to make unfinished gates appear complete.
- Use the isolation prefix in [testing](testing.md#isolation), short private
  socket paths and deterministic fixture markers. Never install or restart a
  user's daemon, use ambient tmux sockets, or touch real sessions for validation.
- Keep the last accepted default path working between commits. Product changes
  require relevant regression gates; broad tests run at the named boundaries,
  not after every documentation edit. Missing environments are explicit
  blockers for their gate, not passes or permission to weaken tests.
- Reproduce baseline failures before attributing them to TS. An unrelated
  pre-existing failure may remain tied to its exact ticket/evidence while
  focused work proceeds. A failing path changed by the slice blocks acceptance.
  Final qualification cannot hide outstanding required failures.
- No new configuration/GUI/transport/terminal engine project. No general server
  rewrite, unconditional dependency upgrade, speculative extra protocol, or
  unrelated TODO sweep. If a prerequisite cannot satisfy the approved design,
  retain the last verified slices and record the precise blocker in Status.

### TS0 — Establish the real baseline

Read Cargo.lock, current tests and the design's implementation map. Run isolated
`make test`, `make parity`, `make lint`, and `make perf` on the available supported
host. Record failures and exact failing observations, host/toolchain, reference
tmux provenance, and baseline performance. TMUX-80 tracks the unestablished full
gate; do not infer green from the 2026-11-06 result. Preserve actual outputs in
CI artifacts or the experiment's working directory and put concise findings and
reproduction commands in Status/performance documentation.

Reconcile TMUX-67's obsolete version claims and the undocumented 10,000-row copy
benchmark. Recheck affected grid intentional differences against the pinned
tmux 3.8 before changing their entries. Do not upgrade dependencies merely
because the stale ticket says to. Map each design UX invariant to an existing
test or add a focused missing observation, especially raw effect counts and
same-pane progress under a slow consumer.

Inventory every direct terminal mutation and raw-output consumer by symbol.
Inventory the real attach path versus `RenderBenchmark`; establish the current
performance measurements as provisional until TS1 removes its duplicate path.
**Exit:** an honest baseline and concrete invariant/mutation inventory, not an
unsupported "all tests pass". Reproduced in-scope regressions are the first fix.

### TS1 — Separate display state from effects

Extract `src/server/render.rs` and the minimum shared package/library boundary
needed for production tests and benchmarks (TMUX-68; only the relevant part of
TMUX-60). Keep the binary/CLI surface and dependency model unchanged. Benchmark
fixtures stay behind an explicit development feature and are excluded from the
normal release binary; the benchmark calls the exact production encoder.

Introduce immutable `DisplaySnapshot`, typed persistent mode/cursor/chrome
state, and ordered one-shot effects. Make rendering pure with respect to pane
state and input focus. Preserve current policy and once-per-connection effect
semantics through redraw, equal-cell frames, and write errors. Keep the old
rendering representation temporarily to isolate this behavioral refactor.

**Gate:** focused `attached_client_pty`, `tmux_notifications`,
`tmux_terminal_modes`, `tmux_input`, `tmux_paste`, `tmux_copy_cells`,
`tmux_targeting`, `protocol_version`, and `parity_contract` suites; lint; corrected
production-path `make perf`. Update baseline measurements before speed claims.

### TS2 — Compose once and diff cells directly

Build `ComposedFrame` from the same immutable inputs, outside the global state
lock, and diff it directly. Include all panes/chrome/overlays, attributes and
link spans, cursor and mode transitions. Handle stale layout/size generations
and partial writes according to the design. Do not use a second terminal parser
to infer what tm just rendered. Add precise invalidation only after every
state/effect source is accounted for; idle clients still wait rather than poll.

Use the old implementation as a test-only equivalence oracle during migration,
then remove the redundant production implementation. Apply the design's 2x
target, 25% promotion threshold, regression limits and existing frame budgets.
**Gate:** `make test`, `make parity`, `make lint`, corrected `make perf`, plus
paired end-to-end typing/copy/noisy-pane tests. No existing parity exclusion is
broadened. If the performance threshold is missed, profile before proceeding.

### TS3 — Make retained terminal state authoritative

Introduce `PaneTerminal`; preserve the selected semantics while moving live
capture/history, hyperlink/tab handling, formats, metadata and rendering to
incremental semantic state. Stop whole-buffer clones on PTY reads and
whole-history scans on keystrokes (TMUX-71). Inventory frozen copy sources and
linked clones now, but retain their old path until TS4 supplies a faithful
clone/restore. Do not approximate private parser continuation state to delete
`raw_output` early. Audit linked/grouped windows before consolidating backing
state; one physical PTY read must not become multiple stream records.

Make terminal mutations use the shared `feed`/`apply_control` boundary that TS5
will sequence. Preserve current copy-mode ownership; observer-local view state
is a later separate concern. No terminal-effect callbacks execute during
capture, cloning or read-only inspection.

**Gate:** focused `terminal_corpus`, `terminal_bounds`, `tmux_history`,
`tmux_copy_cells`, `tmux_notifications`, `tmux_terminal_modes`, and feature-gated
`tmux_unicode_history`/`tmux_histories`; lint and performance for live-path
changes. Include hyperlinks/tabs and styled, wrapped, resized history beyond
the old checkpoint budget. TS4 owns the final raw-buffer retirement gate.

### TS4 — Prove complete checkpoints

Implement `TerminalCheckpointV1` with checked encode/decode and exact
backend/schema identity. Use narrow pinned vt100/vte patches where necessary,
with licenses/provenance and their own tests. Capture the inner VTE parser as
well as both screens and tm sidecars. Include historical row widths and the
history growth bookkeeping needed by later resize; do not serialize only cells
or trust `OutputState.pending` as proof of a safe parser boundary.

Add `tests/terminal_checkpoint.rs` (or an equivalently focused suite) for every
continuation case in the design, including the concrete `ESC (` / `B` failure,
full history then grow-height resize, alternate-screen return, and malformed
checkpoint rejection. Define the cut after daemon query/effect processing so
restoration cannot duplicate already-consumed effects. Preserve exact cell
data rather than reconstructing it by printing strings.

Use the proven clone/restore path for the remaining frozen copy sources and
linked clones. Remove the last production replay consumers and `raw_output`
only after their capture/copy/history/alias tests pass. Keep row-sharing out of
the codec change; TS5 introduces that separately.

**Gate:** deterministic prefix/checkpoint/suffix equivalence, decoder bounds,
upstream engine tests for modified code, focused history/terminal regressions,
then full test/parity/lint and performance for raw-buffer retirement.
Existing-pane streaming is forbidden until this gate passes.

### TS5 — Own snapshots and ordered output without blocking ingest

Implement the immutable checkpoint cut, memory admission/accounting, sequenced
output/control records, bounded per-pane journal, and cancellation/cleanup.
No full-history clone or serialization while holding the global topology lock.
Use the prescribed narrow row-sharing/copy-on-write patch, retaining row
metadata by value and auditing every mutator. Reserve potential retained
backing before capture; live traversal of mutable state cannot masquerade as a
snapshot. Enforce limits before allocation, including data still pinned by a
blocked writer or retired snapshot. Measure zero-observer overhead.

Cover resize/re-anchor, reset, clear-history, history-policy changes, death and
respawn in the same sequencing boundary. A missing operation invalidates the
subscriber explicitly. A journal is lazy and shared, never a second unbounded
transcript. Add deterministic tests with tiny limits and barriers for precise
race/cap coverage. Keep snapshot errors confined to the observation lane.

**Gate:** exact state at a cut plus every subsequent event, output/control race
tests, memory accounting, unchanged detached/TUI behavior, and same-pane plus
unrelated-pane progress with a blocked consumer. Fix the TMUX-63 blocked pipe
reader only if it prevents this shared ingest contract; retain pipe semantics
and prove the affected producer progresses, not merely another command.

### TS6 — Deliver a real stream consumer

Add `ObservePaneV1` and typed stream messages to the existing local protocol;
bump the preamble version and golden bytes together. Fresh checkpoint and
retained-cursor resume obey the exact identity/fence rules. Refuse unknown
backend versions, dead panes, stale cursors, oversized snapshots and admission
failures clearly. A subscriber is an observer, not an attached TUI client.

Provide a development example and shared test client that opens the real socket,
decodes checkpoints/events, drives its own `PaneTerminal`, and exposes safe
text/state summaries. It must exercise production code, never dump raw PTY data
to the host, and suppress terminal-generated query/effect callbacks. Demonstrate
two independent local viewports/selections while an ordinary TUI client works.

**Gate:** new `tests/pane_stream.rs` and production-protocol goldens/malformed
tests; two observers plus TUI; disconnect at every bootstrap phase; exact
resume or explicit resync; one daemon reply per query; no historical effects;
stale incarnation rejection; bounded nonreader teardown; `make test`,
`make parity`, `make lint`, `make perf`. Document the actual observer interface
and limits without advertising native GUI or remote support.

### TS7 — Qualify and close the campaign

Run the design's adversarial matrix and paired optimized benchmarks, including
1/4/16 panes, 1/2/4 clients, 10,000 history rows, copy under output, attached and
detached producers, bootstrap/resume, and nonreaders. Report total process work,
memory, transport bytes and input/control latency, including streaming losses.
Do not count an unmeasured replica or skipped history as a performance win.

Run isolated `make test`, `make parity`, `make lint`, `make perf`, and
`make qualify` on macOS arm64 and Linux x86_64/arm64, using CI/available hosts as
appropriate. Record exact artifacts and results. Missing targets remain
`Needs environment`; acceptance of verified earlier slices is not revoked,
but the campaign cannot claim final platform qualification without evidence.

Remove temporary dual rendering paths and experiment-only production code.
Update architecture, testing, performance and any genuinely resolved TODOs;
the parity matrix changes only with its own reference evidence. Status should
say what shipped, measured results, supported stream/schema limits, any exact
remaining blocker, and whether the campaign is complete. A native GUI and a
network transport are explicitly not prerequisites for completion.

## Later

Details and priorities are in [work/tickets](../work/tickets).

- Match session and pane format values: TMUX-11, TMUX-12, TMUX-13, TMUX-17.
- Match layout, placement and resize behavior: TMUX-15, TMUX-24, TMUX-27, TMUX-30, TMUX-32, TMUX-34, TMUX-35, TMUX-37, TMUX-44.
- Match pane modes and copy mode: TMUX-18, TMUX-26, TMUX-28, TMUX-49.
- Match format comparisons and aliases: TMUX-20, TMUX-23, TMUX-25, TMUX-47.
- Match key names and modifiers: TMUX-22, TMUX-48.
- Match target parsing and pane targets: TMUX-31, TMUX-45.
- Restore terminal state after a client is killed: TMUX-33.
- Match status window overflow: TMUX-46.
- Preserve last-pane and last-window history: TMUX-14, TMUX-36.
- Match pipe input and time expansion: TMUX-19.
- Match choose-mode filter truth: TMUX-21.
- Split remaining server responsibilities and centralize option defaults: TMUX-60, TMUX-61 (TS1 extracts rendering only).
- Improve daemon crash reporting and transient error handling: TMUX-62.
- Make pane spawning safe across fork and partial failure: TMUX-64.
- Restrict protocol requests to valid command combinations: TMUX-65.
- Use locked dependency builds: TMUX-66.
- Reconcile dependency/grid-limit follow-ups after TS0 checks the actual lock: TMUX-67.
- Explain the killed-pane targeting failure: TMUX-72.
- Bound unterminated SGR mouse input: TMUX-73.
- Prevent log and lock sidecars from following symlinks: TMUX-74.
- Diagnose oversized control sequence and external-stop test flakes: TMUX-75, TMUX-76.
- Resolve the unused detached field: TMUX-69.
- Report the actual build version: TMUX-70.
