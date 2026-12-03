# Terminal state, rendering, and pane streams

This is the approved design for the **TS** campaign in [the roadmap](roadmap.md).
The roadmap's Status is the only execution handoff. This document specifies the
design and acceptance contract; it does not claim that the work is implemented.

## Decision

Make tm's durable pane state independent of its TUI presentation. Improve the
existing TUI first, then expose an explicit, bounded, read-only pane stream to
clients that actually contain a terminal emulator. Keep the existing TUI as the
normal interface. Do not move its input, copy mode, or layout semantics into a
new frontend during this campaign.

The outcomes are:

1. Compose and diff typed display state directly, without serializing a full
   ANSI frame and parsing it again to discover the changes.
2. Represent the state needed by capture, history, tabs, hyperlinks, and copy
   mode directly; stop cloning retained output on each read during live copy.
3. Provide a tested pane subscription with complete bootstrap, ordered PTY
   bytes and state-changing operations, bounded retention, and explicit failure
   when continuity cannot be preserved.

The third outcome is a foundation for an emulator-aware frontend, demonstrated
by a real headless client in this repo. It does not by itself give the enclosing
terminal native per-pane scrolling or selection. This campaign does not build a
GUI, change normal keybindings, or promise lower bandwidth for full streams.

## Evidence and limits of the analogy

Research date: 2026-12-02. Repository baseline inspected:
`5cb32e96ae0eb1181ca63fb21278a6f42947f0c4`.

- [Mitchell Hashimoto's exact post](https://x.com/mitchellh/status/2128264539456278960)
  proposes integrated terminal/transport/multiplexer clients receiving the full
  PTY stream. Its diagrams describe a native Rex client and a remote SSH/tmux
  comparison. Their process/PTY counts are not measurements of local tm. The
  post was read through its [text mirror](https://api.fxtwitter.com/mitchellh/status/2128264539456278960)
  and both attached diagrams; the author/id and attachments were also checked
  against X's syndication response.
- [Rex's published API](https://www.superlogical.com/rex/docs/reference/api)
  separates block data connections from control operations, fences a bootstrap
  snapshot with an event sequence, and closes control connections more than
  8 MiB behind rather than skipping events. That 8 MiB rule is for control
  events, not a documented terminal-stream memory bound. Our limits below are
  tm design choices, not copied claims about Rex internals.
- [Session Restore](https://www.superlogical.com/rex/docs/features/session-restore)
  says the server keeps terminal history across client restarts.
  [The CLI](https://www.superlogical.com/rex/docs/reference/cli) exposes screen
  and scrollback capture. Full PTY streaming does not imply deleting canonical
  server state or depending on a live client to answer terminal queries.
- No public Rex implementation or OSS license was found in the
  [official organization](https://github.com/superlogical),
  [installation docs](https://www.superlogical.com/rex/docs/installation), or
  [release announcement](https://www.superlogical.com/updates/public-testing-beginning).
  Free and self-hostable do not establish an open-source license. Public
  libghostty is a separate project. No Rex code was inspected or copied.

Relevant tm implementation at the pre-TS1 design revision:

| Path / symbol | Current constraint |
| --- | --- |
| `src/server.rs::attach_client` | Builds a full ANSI frame under the shared state lock, reparses it in a per-client `vt100::Parser`, clones screens, then derives a delta. |
| `render_session_with_clear` | Also changes focus/mode bookkeeping and consumes pending clipboard/bell effects; it is not a pure renderer. |
| `spawn_reader`, `retain_raw_output`, `checkpoint_raw_output` | Parse output, retain an adaptive 1–32 MiB raw buffer, reconstruct history checkpoints, and clone the buffer during live copy refresh. |
| `src/model.rs::{Pane, CopySource}`, `src/copy_mode.rs`, `src/capture.rs` | Capture, copy, format inspection, hyperlinks, and cloning depend on the retained representation. |
| `src/terminal.rs::OutputState` | Supplements vt100, holds partial input and mode state, and generates terminal replies. |
| `benches/tm_performance.rs`, `RenderBenchmark` | The delta benchmark duplicates part of the attach path and omits its complete effect/sync behavior (TMUX-68). |

Read the actual dependency lock before changes. At this revision Cargo.toml uses
vt100 0.18.1, laputa-ptytest 0.5, and rustybench 0.6; the versions in TMUX-67 are
stale. The current integration branch's full gate is unestablished (TMUX-80).

## UX contract

The existing [parity matrix](parity.md), compiled profiles, and named regression
tests are binding. This is the tested subset of tmux 3.8, not a new promise of
all tmux features. Every existing passing row must stay passing. An intentional
difference may be retired with reference evidence; do not broaden exclusions,
weaken assertions, add blanket ignores, or relabel regressions as tm-only.

Preserve:

- CLI flags, outputs, exit codes, pane targeting, `TM_SOCKET`/`TM_PANE` context,
  normal `C-a` and isolated baseline `C-b` profiles, and compiled configuration.
- Session/window/pane lifetime, detach/reattach, normal layout/zoom, status,
  prompts, overlays, pane labels, mouse coordinates, and existing sizing policy.
- Unicode width/combining behavior, cursor and attributes, soft wraps, capture
  flags and bytes, history limits, search, copy selection, tabs and hyperlinks.
- Capability-gated mouse, focus, bracketed paste, synchronized updates and
  extended keys; existing input ordering, prefix/repeat timing, and paste
  framing even when sequences arrive one byte at a time.
- One initial full clear in the existing attached fixture, no routine clear
  flashes, unchanged-frame silence, alternate-screen setup and graceful tty
  restoration, and responsive commands/other panes with a slow attached client.
- Selected clipboard/bell policy: application OSC 52 is ignored under
  `set-clipboard=external`; a user copy reaches each eligible connected client
  once; `off`, capabilities and visual-bell suppression continue to work.
- Private socket/owner checks, bounded input and protocol allocations, the
  version preamble, cross-version `kill-server`, and no automatic replay of a
  mutating request whose execution is uncertain.

Known failures are not guarantees: SIGKILL restoration (TMUX-33), some resize
and multi-client geometry parity, grid intentional differences, and the stalled
pipe helper (TMUX-63) already need work. Record their baseline evidence. TS must
not worsen them; unrelated fixes do not become prerequisite scope by accident.
Graceful restoration and all newly added error paths remain required.

### Existing UX evidence

| Invariant | Executable observations |
| --- | --- |
| CLI flags, outputs and exit codes; pane targeting and environment | `tmux_cli_flags`, `tmux_core_compat`, `tmux_targeting::commands_in_a_pane_resolve_omitted_targets_from_that_pane_like_the_reference`, `tmux_cwd` |
| Compiled configuration, normal C-a and isolated C-b | `tmux_config_compat::compiled_defaults_ignore_tm_config_and_home_tmux_conf`, `tmux_input::literal_prefix_bindings_match_reference_bytes`, `tmux_bindings`; the reference profiles are under `tests/reference/` |
| Session/window/pane lifecycle, detach and reattach | `tmux_lifecycle`, `tmux_lifecycle_rows`, `tmux_histories::{topology_histories_match_the_reference,attached_histories_match_the_reference}`, `tmux_apps::less_survives_resize_detach_and_reattach_without_idle_frames` |
| Layout, zoom, sizing, status, prompts, overlays, labels and mouse coordinates | `tmux_layouts::zoom_and_unzoom_match_reference_geometry`, `tmux_status`, `tmux_bindings` (prompts and display-panes), `attached_client_pty::attached_client_captures_panes_colors_mouse_scroll_and_border_resize`, `terminal_corpus::attach_one_row_smaller_than_the_window_keeps_pane_content_like_the_reference` |
| Unicode width and combining cells, cursor/attributes, wrapping, capture and history | `terminal_corpus::vt100_corpus_rendering_matches_the_reference`, `tmux_history`, `tmux_unicode_history`, `tmux_copy_cells::wide_combining_and_styled_cells_copy_the_logical_text` |
| Copy search, selection, tabs and hyperlinks | `tmux_copy_mode_compat`, `tmux_copy_cells::hyperlink_cells_copy_text_and_preserve_the_link_in_capture`, `server::tests::{copy_mode_redraw_clears_long_tail_before_a_short_tabbed_row_headlessly,pane_mouse_bindings_report_osc8_hyperlinks_headlessly}` |
| Capability-gated modes, exact input order, repeat timing and byte-cut framing | `tmux_modes`, `tmux_terminal_modes` (including exact sync brackets), `tmux_input` (split prefix/extended/mouse/focus and repeat), `tmux_paste`, `tmux_liveness::nonreading_pane_keeps_ordered_input_without_drops` |
| One initial clear, idle silence, alternate screen, and graceful tty restoration | `attached_client_pty`, `tmux_apps`, `tmux_terminal_modes::attach_owns_modes_once_and_restores_them_on_detach`, `tmux_signals` |
| Slow attach consumer, same and other pane progress, and control responsiveness | `tmux_liveness::a_stalled_attach_client_does_not_block_other_sessions`; the PTY is not drained, but this does not measure kernel socket saturation or subscriber memory |
| Application OSC 52 external policy, user OSC 52, off/capability gating, audible/visual bell | `tmux_notifications` counts raw OSC 52/BEL; `tmux_terminal_modes::terminal_features_sync_and_clipboard_select_for_the_term_like_the_reference` exercises capability selection |
| Private sockets and owners, bounded input/frames, version and cross-version stop, no mutating replay | `socket_permissions`, `tmux_lifecycle_rows::socket_is_private_and_only_tm_writes_a_diagnostic_log`, `terminal_bounds`, protocol unit tests, and `protocol_version` (including loss of the reply after receiving a mutating request) |

## Ownership and module boundaries

Keep one canonical terminal model per pane in the daemon, including when zero
clients are attached. The daemon remains authoritative for PTYs, input routing,
query replies, capture/history, logical layout, and effective PTY dimensions.

Audit linked/grouped windows explicitly: `Pane::linked_clone` currently copies
parser state with the same pane ID and PTY, and the reader visits every alias.
The physical pane/incarnation owns the journal; append a physical read once,
outside that alias traversal. Keep window-local presentation/copy context
separate. During migration, compatibility views may remain, but aliases must
not create duplicate stream records or competing resize authorities. Prove
supported linked-window behavior before consolidating their terminal backing.

Extract only boundaries needed by these consumers:

| Component | Owns | Must not do |
| --- | --- | --- |
| `PaneTerminal` in `src/terminal/` | Engine plus semantic sidecars, retained history, feed/apply-control, checked checkpoint/restore, read-only views | Execute clipboard/open-URL callbacks or write to client ttys |
| TUI rendering in `src/server/render.rs` | Immutable `DisplaySnapshot`, `ComposedFrame`, direct diff/encoding, per-client delivered display state | Reparse its own ANSI output or mutate pane state while drawing |
| Pane stream in `src/pane_stream.rs` | Per-pane ordered records, bounded journal and subscription lifecycle | Own PTYs, change focus/size, or make a slow reader block ingest |
| Daemon request/lifecycle code | Mutations, sequencing, policy, query replies, client registration | Perform socket writes or wait for subscribers under the shared state lock |
| Headless reference consumer | Its terminal replica, local scroll/selection, stream validation | Send terminal-generated responses or raw output to its enclosing tty |

Use the existing Rust terminal engine. No new runtime, database, network stack,
terminal engine, shell-out transport, or Zig/C build dependency is needed here.
Narrow pinned Rust patches to vt100/vte are authorized if their public APIs
cannot express an exact checkpoint; retain licenses and record upstream tags,
SHAs, patch purpose, and tests under the vendored directory. Do not fork an
entire desktop terminal. Do not create a generic plugin or transport framework.

### Direct TUI composition

First separate state from effects, then replace the rendering representation:

1. Under the state lock, resolve client context, layout, copy viewport, chrome,
   cursor, capabilities, and effective options at a display revision. Take
   immutable row/state references where possible; do not clone all history.
2. Outside the lock, compose a complete client surface: pane cells, borders,
   status, overlays and final cursor. A dirty pane row alone is not a complete
   frame. Include wide-cell continuation, combining text, styles and link spans.
3. Diff `ComposedFrame` against that connection's last delivered frame and
   encode once. Initial attach/explicit redraw/resize can use a full frame;
   ordinary updates do not clear the screen. Reset attributes/link state at
   composition boundaries so panes cannot bleed into chrome or each other.
4. Preserve mode transitions and synchronization brackets explicitly. Equal
   cells do not mean equal cursor, modes, title, chrome or pending effects.
5. Advance the delivered frame only after the transport writer successfully
   completes the entire frame write, not when it enters an application queue.
   A partial-write/error closes that connection and discards its baseline;
   never reuse a half-delivered baseline or resend input on reconnect.

A snapshot carries layout/size/capability generation. Before starting a write,
discard/rebuild it if that generation became obsolete. A single writer owns
each connection's byte order; a frame already in flight completes or the
connection closes. Never interleave two partially written frames. A later size
change forces the next complete refresh. Output-only revisions may coalesce.

Move one-shot effects out of render calls. Use per-client ordered effect
records with an ID, policy/capability decision, and the display revision at which
they become eligible. Display coalescing cannot regenerate or silently consume
them. Within a healthy connection they are delivered once in order; after an
uncertain disconnect do not replay them to a new attachment. This is not an
exactly-once guarantee across crashes. Persistent title/mode state is distinct
from historical notifications; focus-to-PTY transitions happen at input/control
state transitions, not by calling a renderer.

Effects mean those accepted by existing policy, including its bell coalescing,
not one output event for every raw BEL byte. Bound each TUI connection to 256
pending/in-flight effect records and 32 MiB total effect payload/encoding
storage; preserve the existing protocol ceiling for each emitted frame. A
non-coalescible effect that would overflow closes that client through the normal
restoration/error path; it never blocks a producer or grows an unbounded queue.
Do not silently discard distinct accepted clipboard operations. Test overflow,
short/interrupted writes, and the producing pane's continued progress.

During migration the old renderer may remain a test-only oracle. Remove it
from production after the equivalence and performance gates; do not ship two
indefinite TUI implementations or a hidden default-switch knob.

### Complete terminal state and history

Migrate all raw-output consumers to the semantic model before retiring
`Pane.raw_output`: live/frozen copy sources, capture and its flags, hyperlink
hit testing and rendering, tabs, history formats, linked clones, and metadata.
Keep incremental title/path parsing at the PTY boundary; a whole-history scan
per read is forbidden. History remains bounded by the selected contract and
preserves trailing blanks, wrapping, styles, links and tab identity.

#### Baseline mutation and retained-output inventory

| Boundary | Direct operations before migration |
| --- | --- |
| Initialization and aliases | `Pane::{new,empty,linked_clone}` and `ServerState::new_pane` construct or replace parsers. The alias clone replays `Pane.raw_output` and copies the buffer without cloning transient `OutputState`. |
| PTY output | `spawn_reader` calls `OutputState::process` for every alias of the PTY, takes bell and query effects, writes query replies, retains bytes and refreshes live copy. `replay_terminal_bytes` handles parser feeds and synthetic wrap/REP/alignment writes shared by ingest and `terminal::replay`. |
| Geometry | `Window::reflow` reaches `resize_parser_to_rect` for normal and zoomed panes; it sets the grid size and may feed a synthetic re-anchor, then `OutputState::reset_transient` clears wrapper state. |
| Reset and history changes | `execute_request_inner`'s `SendKeys -R` resets `OutputState` and sends RIS to the parser, without clearing the retained byte buffer. `ClearHistory` changes the floor, checkpoints and rebuilds the parser, and exits copy mode. `ServerState::respawn_pane` replaces parser and wrapper and clears raw/history/copy state. `set_global_option` changes the history limit for future parser creation and raw retention budget, not existing parser capacity. |
| Retention | `retain_raw_output` appends bytes and invokes `checkpoint_raw_output` over budget; checkpointing reads the grid/history and wrapper state, substitutes synthetic bytes, and resets the history floor. |
| Copy/viewport mutations | `CopyModeState::{new,mouse_position,mouse_down_position,execute,refresh_now,refresh_live}` can change the viewed offset through `sync_parser`; `execute` and `ServerState::execute_copy_action` reset it on exit. `copy_source_parser` resets the cached parser viewport on checkout. `CopyModeState::row_text`, `parser_history_len`, `history_rows`, `wrapped_rows` and `capture_row` temporarily change and restore scrollback while reading. |
| Non-pane parsers | `attach_client` reparses composed display frames in its per-client encoder shadow. `RenderBenchmark::{new,enter_copy_mode_with_history,render_delta_frame}` seed synthetic pane state or mutate the benchmark shadow; these are not PTY events. |

| Retained-output reader | Consumption before migration |
| --- | --- |
| `spawn_reader`, `terminal_path`, `terminal_title` | Scan the retained 4 KiB tail for title and cwd and clone the complete retained buffer for active live copy refresh. |
| `ServerState::{enter_copy_mode,execute_copy_action}`, `Pane::enter_copy_mode`, `CopyModeState::{new,refresh_now,refresh_live}` | Freeze source bytes (or live screen fallback), clone the relevant buffer at entry/refresh, and reconstruct tab lines through `tab_lines` and `raw_terminal_lines` for copy's history/search/selection reads. |
| `copy_source_parser`, `replayed_copy_source_parser`, `parser_for_pane` | Replay frozen or live bytes for rendering, copy commands, mouse/copy hit testing and scrollbars; the first helper caches by dimensions/history limit. |
| `ServerState::{capture_pane,mouse_context_for_pane}`, `format_pane` | Capture uses the live parser plus `raw_hyperlink_row`; mouse/format paths select live or frozen bytes to run `mouse_hyperlink_at` and reconstruct hit-testing state. |
| `pane_content_for_format`, `Pane::linked_clone`, `ClearHistory` dispatch | Replay for format searches, alias creation and preserved visible state after clearing history. |

TS3 moves live reads to `PaneTerminal`. Indexed engine rows expose text,
styles, wrap flags, links and intact tabs without changing the viewport. OSC
2/7 metadata is decoded as complete sequences arrive, and clearing history
discards the retained rows without replaying the live parser. Copy navigation
reads rows on demand; an explicit search may still traverse the retained
history if the match is far from the cursor.

TS4 uses callback-free typed checkpoints for both former replay paths.
`copy-mode -s` freezes the original source state, derives a view at the target
geometry, and re-derives that view only when geometry changes. Linked/grouped
windows fork the engine and wrapper together. These aliases share the PTY
but not their parser, geometry, or copy-mode state. The reader fans a single
physical read out to the aliases by PTY PID; the pipe branch receives it once.
TS5 must sequence physical reads before any per-alias fanout, not publish one
record per parser update. Its stream cut will populate the codec's incarnation,
sequence, byte offset and geometry epoch; local forks need no stream position.
Pane title and current path remain pane-owned delivery metadata, not pending
effects in the restored terminal.

Checkpoint type: `TerminalCheckpointV1`, tagged with the exact backend/schema
ID, pane incarnation, event sequence, byte offset, geometry epoch, dimensions,
history floor and retained bounds. It contains all state that can affect a
future supported input suffix:

| State | Required fields |
| --- | --- |
| Screens/grids | Both grids, size, current/saved cursor and attributes, margins, current/saved origin, wrap-pending, mode bits, mouse mode/encoding, cursor style, engine `last_char` |
| History/rows | Capacity, viewport offset, `unbounded_len`, row order, each row's own width and soft-wrap flag; historical widths may differ from current screen width |
| Cells | Exact retained UTF-8 bytes/length, empty versus written-space cells, wide/continuation flags and attributes; no width recalculation or Unicode normalization |
| VTE | Parser state, intermediates/count, parameters/subparameters/partial parameter, ignore flag, OSC bytes/spans, and partial UTF-8 |
| tm state | `OutputState.pending`/`last_printed`, wrap/focus/extended keys, history floor, hyperlink/tab metadata and other sidecars needed by existing consumers |

Preserve supported engine/sidecar state; this is not authorization to implement
every terminal charset/mode. In particular, retain existing unsupported-mode
behavior rather than inventing new emulation while writing a checkpoint.
Export only after records through N have updated canonical state and their
query replies/TUI effects have been drained into authoritative delivery paths.
Restoring a checkpoint never schedules those historical effects again. Keep
replica-local scrolling above the canonical state; it cannot mutate the stored
canonical viewport offset or subsequent stream interpretation.

Visible cells or `state_formatted()` are not this checkpoint. Neither is the
existing bounded `raw_output`, which contains synthesized/lossy checkpoints.
In vt100 0.18.1, cloning `Screen` does not clone its private `vte::Parser`.
`OutputState.pending.is_empty()` is not a safe-boundary certificate: after
`ESC (` the VTE parser can still await a charset final byte. Preserve the
actual state; never infer parser ground from that wrapper buffer alone.

Implement checked, versioned field serialization, not a Rust memory dump,
`transmute`, private-layout assumption, or unvalidated object deserialization.
Validate counts, dimensions, byte limits and enum states before allocation.
The initial wire checkpoint is backend-specific. A consumer must advertise
that exact backend/schema. Do not claim another emulator can import it.

The proof obligation is **future-suffix equivalence**: feeding prefix P,
checkpointing/restoring, then feeding S must match continuously feeding P+S,
including replies/effects as observable records and the output of future
capture/copy operations. Test cuts inside every relevant escape/UTF-8 sequence,
not just matching one screenshot immediately after restore. Snapshot restore
itself produces no external effects. A missing capability fails explicitly;
it cannot fall back to a blank terminal or a truncated transcript.

## Pane stream v1

This lane is deliberately read-only. Existing commands remain the route for
mutations. It is not a new interactive attach mode and does not register as a
legacy attached client, change `list-clients`, focus, window sizing, session
attachment state, or PTY `TERM`. A stream does not keep the last session alive.
Local viewport and selection state belong to its consumer and cannot affect
another observer or the existing TUI's pane copy mode.

Use the existing private Unix socket and version handshake with a new explicit
`ObservePaneV1` request. Bump `PROTOCOL_VERSION` and goldens together. Each
observation connection subscribes to one stable pane ID; ordinary control
commands use their own existing connections. Do not add TCP, WebSockets,
authentication services, SSH execution, or changes to normal attach negotiation.

An observation request supplies the supported backend/schema and either
`Fresh` or an exact resume cursor. A resume cursor is valid only for a consumer
that still holds the corresponding replica; a new process without that state
must ask for `Fresh`. The cursor is the consumer's last fully validated and
applied complete event: daemon instance, pane incarnation, backend/schema,
event sequence and corresponding byte fence. No separate server Ack protocol
is needed. Reject cursors inside records or with inconsistent event/byte fences.
Add a dev/example consumer, not a normal CLI command that
prints untrusted raw terminal bytes. Unsupported schema, dead pane, stale
incarnation, resource limits, and unavailable checkpoints return typed errors
before any stream state is accepted.

### Ordering and identity

- Every daemon has a new instance ID; every pane spawn/respawn has a new
  incarnation. Pane number alone cannot identify a stream across replacement
  or restart. Checked counter overflow ends the stream, never wraps identity.
- Each incarnation has a contiguous `u64` event sequence. `Output` also carries
  absolute PTY byte start/end offsets. Preserve exactly the bytes read from the
  PTY, including arbitrary byte values and split sequences; do not normalize,
  redact, concatenate across control barriers, or substitute rendered ANSI.
- The same sequencer orders output and every operation that changes terminal
  interpretation: `Resize`, reset, clear-history, and history-policy changes.
  A resize record has the actual effective dimensions and new geometry epoch.
  Consumers apply these operations to their replica, not to their host tty.
- Serialize read application and resize/control application at the same
  boundary as the canonical parser. This is the order the daemon observed and
  applied, not a claim about when an application originally wrote kernel bytes.
  Publish successful size changes consistently with the PTY ioctl; failure
  cannot leave a published geometry that the canonical model did not adopt.
- Audit all direct parser mutations, including re-anchor/layout helpers. Any
  state mutation lacking an equivalent wire operation invalidates the stream
  and requires a fresh checkpoint. Never let a follower silently diverge.
- At normal PTY EOF, `PaneEnd` follows the final drained output. Forced
  kill/respawn/shutdown instead names the final observed/applied event and byte
  position, reason, and whether EOF/drain completed; it cannot promise unread
  kernel bytes. Distinguish unknown exit status and incomplete transport.
  Delivery is best-effort on an already broken connection and cannot delay
  `kill-server`, reaping or cleanup indefinitely. Respawn never concatenates
  old and new programs as one stream; preserve the existing TUI's respawn view
  through the new incarnation's authoritative checkpoint.

Only the daemon writes terminal-generated query replies to the PTY. Replica
callbacks for DA/DSR/DECRQSS and other queries are observed or discarded, never
routed back as input. Preserve the existing negotiated capability profile;
streaming does not authorize advertising unsupported graphics/protocols.

### Bootstrap and reconnect

1. Under the sequencing boundary, capture an immutable checkpoint view at event
   N / byte offset B and establish the subscription to N+1 onward atomically.
2. Serialize/send that checkpoint outside the shared state lock in bounded
   chunks. Live records accumulate only within the limits below.
3. Send `SnapshotBegin`, indexed chunks and `SnapshotEnd` with the same identity
   and N/B fence, then every event after N in order. Publish the replica to its
   reader only after the complete checkpoint validates. No live event before
   the fence can be applied twice and no later event can be lost in the handoff.
4. Resume only when the requested identity/schema matches and every record
   after the fully applied cursor is still retained. Otherwise return
   `ResyncRequired`; the caller discards its old replica and explicitly opens a
   fresh observation. Apply retained terminal-state records exactly once to the
   replica; never re-execute daemon commands, PTY ioctls, keystrokes, or external
   effects.

Checkpoint construction cannot pause ingest while serializing a large history.
Use immutable shared rows/chunks with explicit accounting. If bootstrap cannot
keep up within its bounds, terminate that observation; do not pin unlimited
history, discard live bytes, or loop forever attempting snapshots.

The prescribed ownership implementation is a separate, narrow vt100 row-sharing
patch after the codec is proven: share `Row` cell storage with `Arc<Vec<Cell>>`
(or an equivalent immutable row backing), keep row metadata by value, and route
every cell mutation through one copy-on-write helper. Audit erase, insert,
delete, resize, reset and wide-cell repair, not only character writes. Snapshot
capture copies bounded row handles/metadata and finite parser state at the cut,
not all cell data. Serialization runs outside the global lock. Do not replace
this with a per-pane actor/thread framework or an unsynchronized live scan.
Measure the row-handle capture cost and zero-observer mutation overhead.

Reserve the snapshot's entire potential retained row backing (actual capacities,
deduplicated), handle metadata, parser/sidecar state, and bounded encoder
allowance before taking it. Reservations include rows still shared with the
canonical model, so later canonical copy-on-write/eviction cannot exceed the
observer's admitted cost. Release them on snapshot teardown. Report reserved
capacity separately from incremental allocated bytes. Failed admission only
refuses/cancels the observer; it cannot reject canonical pane output or control.

When the last observer of a pane disconnects, its journal is freed. A sole
observer therefore normally needs `Fresh` on reconnect. Resume is available
only while another observer kept the required journal suffix alive. Do not add
a grace timer, background polling, or persistent transcript to extend this.

### Effects and trust

Raw stream data is untrusted application output, not executable instructions
for the host terminal or authority to access the clipboard/files/network.
The reference consumer never writes it verbatim to stdout. Its emulator runs
with external callbacks suppressed, for historical and live content alike.
Display metadata such as current title and OSC 8 link identity may be retained
as data; restoring them does not open links, ring bells, set a host title, or
write a clipboard. Expose the read-only replica, not a live effect API, in v1.

The existing TUI still delivers its policy-filtered live effects independently.
Do not inject them again through stream replay. A later native interactive
frontend will require an explicit policy/effect contract; that is outside v1.

Run the development consumer with
`cargo run --example observe_pane -- SOCKET %PANE_ID`. It prints bounded,
escaped text summaries, not terminal escape sequences. The same consumer
provides independent local viewport and selection methods to the integration
tests. Its reconnect operation needs the original replica; a refusal or EOF
does not silently switch that replica to a new pane or incarnation.

Protocol version `0x544d000f` carries a typed termination frame with the last
delivered cut: `Budget`, `Lagged`, `PaneGone` (with the drained flag), or
`ServerShutdown`. Pane exit advances the sequence once without advancing
the byte or geometry fence. An observer that cannot fit the new visible grid
sends `Budget` with its last applied cut and closes without changing its
replica. A peer that does not read within the bounded write deadline can
see EOF instead of a termination frame. An unavailable resume cut still
gets `ResyncRequired`; a retained suffix beyond the live allowance gets
`Lagged`.

### Resource bounds and slow consumers

Initial limits below are explicit implementation limits for the new stream
lane, not new caps on existing sessions/history/TUI. Allocation is lazy; with
zero observers there is no stream journal, replica, worker or polling loop.

| Resource | Initial limit and behavior |
| --- | --- |
| Active observation connections | 32 per daemon; reject additional observations |
| Output/chunk wire payload | 16 KiB; existing protocol frame ceiling still applies |
| Journal per observed pane | 4 MiB of records/payloads/metadata shared across observers; evict oldest complete records, making old resume cursors unavailable |
| Live backlog plus wire buffers per observer | 1 MiB including unsent live records, pinned live chunks and encoded chunks queued/in flight; close the lagging observation when exceeded |
| Concurrent checkpoint construction | 1 per daemon; return `Busy` rather than queue unbounded requests |
| Encoded checkpoint | 32 MiB maximum, chunked; `SnapshotTooLarge` leaves the ordinary pane/TUI working |
| Aggregate daemon stream reservations | 128 MiB including journals, pending/in-flight buffers, checkpoint row/backing reservations, encoding allowance and metadata |
| Reference consumer allocation | 64 MiB total. Bootstrap decoding has a separate charge-before-allocation check within that ceiling. Live replay admits a worst-case capacity, not a prediction from output bytes. |

Replica capacity charges two full copies of the primary and alternate
grids plus primary history. Each row is charged at the grid width for
32-byte cells, row backing and bounded metadata. The effective history limit
is the smaller of the configured limit and the number of history rows that
fit after the visible grids, overlap and scratch. `SnapshotBegin` announces
it and the snapshot contains only the newest rows that fit. History-policy
and resize records carry the recalculated effective limit, including on
resume. Narrowing a replica also clips retained rows to the new width.
On resize, a larger history allowance is in effect before rows can be
pushed into history; a smaller allowance trims only after the grid can
pull rows back onto the screen.
Increasing the effective limit makes room for future output; it does not
recover discarded rows. These changes do not trim the producing pane.
A visible grid that cannot fit even with zero history gets `Budget`; a
refused resize leaves the previous replica and cursor unchanged.

Cells already store UTF-8 inline (22 bytes); further combining marks are
dropped once the cell has no room for another scalar, so marks cannot
allocate. tmux 3.8 also uses fixed inline UTF-8 storage (32 bytes). Bounded
replicas retain at most eight hyperlink cells and sixteen tab spans per row,
and 256 distinct live hyperlink payloads of at most 4 KiB each. A new
attribute that does not fit is omitted; a tab still moves the cursor.
tmux 3.8 also bounds links (a 1,024-byte URI cap and retirement of the oldest
entry at 5,000 global entries); the observation replica does not evict a
link still used by retained cells. These metadata limits apply only to the
reference consumer, not the producing pane. Six MiB covers wire and
parser/sidecar scratch, including the one-MiB pending input bound and
8-KiB OSC continuation limit.

An oversized canonical pane may be valid for the TUI but unavailable to stream
v1. The observer never reduces the visible dimensions to meet the limit.
The 1 MiB queue bound does not include the immutable checkpoint backing:
that has its separate reservation within the 128 MiB daemon budget. All live
backlog and actual queued/in-flight encoding buffers do count toward 1 MiB.
Charge shared journal allocations once globally and each consumer for the live
data it pins. Use the conservative snapshot reservation above rather than
callbacks that attempt to charge old rows only when they become unshared.

Encode incrementally; if cumulative encoded size crosses 32 MiB, abort that
incomplete snapshot and leave it unpublished. A compact field/row encoding
must bootstrap the ordinary 120-column/10,000-line text-history fixture within
these limits; also prove correct refusal of a valid oversized pane. Validate
all decoded cell/string counts before allocation. A small encoded record must
not request unchecked dense allocations. Use small test overrides to exercise
exact boundaries and multiplication attacks. Limits are admission ceilings,
not buffers to allocate eagerly.

Writers may block only in their own bounded, cancellable delivery context.
Slow consumers cannot block `spawn_reader`, PTY reaping, locks, or another
connection. Closing a subscription must shut down its socket and reclaim its
writer/retained references even if the peer never reads. Try to send a bounded
`ResyncRequired`/reason frame if possible; if the socket is unwritable, close it
and require the reference consumer to report incomplete delivery. Never wait
for room to send the error. No silent tail-following after lost VT bytes.

Allocate control commands separately from bulk streaming. With one stream per
connection, there is no need for a new priority scheduler in v1. Test command
and focused TUI responsiveness under background output, but do not claim local
Unix-socket measurements demonstrate Rex-style WAN prioritization.

## Verification and promotion

Use [testing isolation](testing.md#isolation) for every build/test/manual run,
short private socket paths, deterministic fixture markers, and cleanup of only
the processes/sockets created by that test. Never install over the user's tm,
attach to a real session, or treat an arbitrary sleep as synchronization.

The roadmap spells out per-slice commands and prerequisites. Required scenarios:

| Area | Required evidence |
| --- | --- |
| TUI equivalence | Existing parity rows plus old/new composed surfaces across panes, zoom, borders, prompt/copy overlays, client sizes, cursor/modes, wide/combining cells and styles; raw-byte assertions for effects, sync and clear behavior |
| Complete checkpoint | Prefix/checkpoint/suffix equivalence at every byte cut for UTF-8, CSI, OSC, DCS, `ESC (`/charset, wrap-pending, saved cursor, margins, primary/alternate buffers, tab changes, links, erased/trailing blanks and later resize |
| Race-free subscription | Force output/control operations at the bootstrap fence and during chunk delivery; continuous observer and restored observer agree at each completed event, with exact identity/sequence/byte accounting |
| Multiple consumers | Two independent replicas scroll/select separately while TUI input, copy mode, capture, focus and window size remain unchanged; zero duplicate application query replies |
| Replay | Bootstrap/resume emits no historical bells, clipboard writes, notifications or terminal replies; state restoration is not an effects stream |
| Slow consumer | Saturate a nonreader, prove bounded allocations and teardown, and require marker progress in the same producing pane, another pane, the fast observer and control requests |
| Failure/lifecycle | Invalid frame/schema/count, mid-frame EOF, truncated checkpoint, stale cursor/incarnation, journal eviction, snapshot overflow, pane kill/respawn, reconnect and daemon shutdown; no leaked workers/fds or silent state loss |
| Shared mutation | Exercise reset, clear-history, history-limit, resize/re-anchor and respawn through normal commands with subscribers attached; compare capture and future output, not only immediate cells |

The PTY harness and tm both use vt100. Same-parser screen agreement can share
the same bug. Continue differential evidence against pinned tmux 3.8, use exact
raw-byte/effect assertions, and add manually specified semantic expectations
for checkpoint internals and metadata. Use vt100's own tests for narrow engine
patches. Do not introduce another production engine merely as a test oracle.

Performance baseline must execute the real production frame encoder, including
effects and sync. Keep the current 16 ms / 32 KiB budgets for their existing
fixtures. Add 1/4/16-pane and 1/2/4-client workloads, quiet typing, full-screen
TUI redraw, noisy output, detached output, attach/reconnect and copy with 10,000
history rows. Record input-to-visible-marker and control latency, lock hold
time, bytes on wire, peak and retained memory, and combined server/client work.
Use repeatable paired optimized runs with the same fixture bytes and results;
no claim based on moving work to an unmeasured client or retaining less history.

Target at least a 2x improvement in the corrected four-pane incremental render
workload. Promotion of the direct compositor requires at least 25% lower median
cost there, existing budgets, and no reproducible >5% p95 latency or peak-memory
regression in ordinary TUI workloads outside measured baseline noise. Record
all workloads, including losses. If it misses, profile and revise the bounded
implementation; do not relax the contract or declare the target already met.

The stream lane is accepted for exactness, boundedness and client independence,
not a universal bandwidth reduction. Report its end-to-end/aggregate costs next
to the default TUI, including high-volume output where streaming may cost more.
Unobserved-pane/TUI overhead from the inactive stream path must remain within
baseline noise (investigate any reproducible >5% regression).

Final acceptance requires the existing test, lint and parity gates, meaningful
stream/checkpoint tests, corrected performance evidence, and release-binary
qualification on the supported macOS arm64 and Linux x86_64/arm64 targets.
Missing hosts are `Needs environment`, never a fabricated pass. Keep verified
slices independently usable; leave only the unverified final gate blocked.

## Explicit exclusions

Do not add GUI/native shortcuts, independent TUI copy semantics, new layout or
size-owner policy, a remote transport, PTY passthrough into generic terminals,
transparent query delegation, graphical terminal protocols, program restart,
OSC 7577 resume, disk transcript storage, a new configuration language, or
Rex wire compatibility. These are separate product decisions, not unfinished
checkboxes of this campaign. The stream lane must be useful and demonstrably
correct without requiring any of them.
