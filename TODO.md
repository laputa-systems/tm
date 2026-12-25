Prefix: TMUX
Next: 86

TMUX-1, TMUX-2, TMUX-3, TMUX-5, TMUX-6, TMUX-7, TMUX-8, TMUX-9, TMUX-10, TMUX-16, TMUX-29, TMUX-38, TMUX-39, TMUX-40, TMUX-50, TMUX-51, TMUX-52, TMUX-53, TMUX-54, TMUX-57, TMUX-55, TMUX-56, TMUX-58, and TMUX-59 are closed
with tests and commits recorded in git history. TMUX-41, TMUX-42, and TMUX-43 are accepted as intentional differences
(`vt100` grid limits listed in `INTENTIONAL_DIFFERENCES`). Add a new entry here only for a reproduced defect that the current
suites do not cover.

### TMUX-11 · P3 · Session format variables are missing or wrong

- **Area:** Formats
- **Where:** `src/server.rs` session format values
- **Problem:** `#{session_group}`, `#{session_created}`, `#{t:session_created}`, and `#{session_width}` expand to nothing in tm, and `#{session_group_size}` is `1` for ungrouped sessions; tmux 3.8 expands them.
- **Recommendation:** Add the values with a `compare_commands` probe of `display-message -p` for each.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-12 · P3 · Default pane_title is empty instead of the hostname

- **Area:** Formats
- **Where:** `src/server.rs` pane title initialisation
- **Problem:** tmux 3.8 sets a new pane's title to the host name; tm leaves `#{pane_title}` empty until the program sets one.
- **Recommendation:** Initialise the title from `gethostname` and add a `display-message -p '#{pane_title}'` probe against the reference.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-13 · P3 · pane_current_command reports the start command

- **Area:** Formats
- **Where:** `src/server.rs` pane format values
- **Problem:** tm reports the pane's start command; tmux 3.8 reports the pane's foreground process name, so it changes when the shell runs a program.
- **Recommendation:** Read the foreground process group of the pane's PTY (`tcgetpgrp`) and its `/proc/<pid>/comm`; probe with a shell that execs `sleep`.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-15 · P3 · resize-pane differs with three or more panes along one axis

- **Area:** Layout
- **Where:** `src/model.rs` `Layout::resize`
- **Problem:** tm lays panes out as a binary tree and moves only the border of the nearest enclosing split. tmux keeps one list of siblings and passes the remaining change on to the next siblings, so `resize-pane -R`, `-L`, `-x` in a row of three panes ends with different widths. The same tree gives a removed middle pane's space to the previous sibling where tmux gives it to the next (`kill-pane`, `break-pane`, `join-pane -s` in a window of three panes). `tests/tmux_histories.rs` `Exclusion::PaneRemovalFromWindowWithThreeOrMorePanes` stops generating them.
- **Recommendation:** Resize over the flattened sibling run of the same axis, with a differential probe for rows of three and four panes.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-17 · P3 · history_size and history_limit formats expand to nothing

- **Area:** Formats
- **Where:** `src/server.rs` pane format values
- **Problem:** `#{history_size}` and `#{history_limit}` are empty in tm; tmux 3.8 expands them to the lines of history and the option value.
- **Recommendation:** Add the values with a `display-message -p` probe after output and after `clear-history`.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-18 · P3 · display-panes is a client overlay in tm and a pane mode in tmux

- **Area:** Modes
- **Where:** `src/server.rs` `enter_panes_mode`, `client_for_mode_target`
- **Problem:** tmux 3.8 puts the target pane in panes mode even with no client attached, and the mode zooms the pane. tm needs an attached client and draws a client overlay. The unused `DisplayPanes` fields have been dropped; `-d`, `-k`, `-N`, `-s`, `-Z` and the template argument remain tm-only.
- **Recommendation:** Rebuild the mode on the pane, then compare it with a raw-PTY attach.
- **Fix with:** reference-parity
- **Effort:** L

### TMUX-20 · P3 · The format comparison operators compare numbers, tmux compares strings

- **Area:** Formats
- **Where:** `src/server.rs` `compare_format_values`
- **Problem:** `#{<:a,b}`, `#{>:a,b}`, `#{<=:a,b}`, and `#{>=:a,b}` compare numerically when both sides parse as numbers; tmux 3.8 uses `strcmp`, so `#{>:5,10}` is true there. `list-buffers -f '#{>:#{buffer_size},10}'` lists a 5-byte buffer in tmux and not in tm.
- **Recommendation:** Compare as strings and check `#{==:}`, `#{!=:}`, and the four orderings with a differential `display-message -p` probe.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-22 · P3 · send-keys knows few key names and no modifier combinations

- **Area:** Keys
- **Where:** `src/command.rs` `key_bytes`
- **Problem:** tm types `BSpace`, `DC`, `IC`, `Home`, `End`, `PageUp`, `PageDown`, `PgUp`, `PgDn`, `NPage`, `PPage`, `Insert`, `F1` to `F12`, `KP0`, `KP/`, `KPEnter`, `S-Tab`, `M-Enter`, `M-Space`, `C-Up`, `M-Up`, `S-Up`, `C-S-a`, `M-C-a`, `C-1`, `C-?`, `^a`, and any key name whose case differs (`enter`) as text, and sends `Home` and `End` as `ESC [ H` and `ESC [ F`. tmux 3.8 sends the key (`Home` is `ESC [ 1~`, `F1` is `ESC O P`, `C-Up` is `ESC [ 1;5 A`).
- **Recommendation:** Port tmux's key name table and the `input_key` encoding (cursor and keypad modes, modifier parameters), then probe every name against the reference.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-24 · P3 · window_layout and the default list-panes line differ from tmux

- **Area:** Formats
- **Where:** `src/server.rs` `format_pane`, `list_panes`
- **Problem:** `#{window_layout}` expands to nothing; tmux 3.8 prints a JSON layout such as `{"V":2,"L":{"t":"p","w":80,"h":24,"x":0,"y":0,"a":true,"i":0,"I":"%4"}}`, so the default `list-windows` line differs in its `[layout ...]` column. The default `list-panes` line is `%4: 0 *` in tm and `0: [80x24] [history 0/10000, 960 bytes] %4 (active)` in tmux.
- **Recommendation:** Add `window_layout` from the layout tree and port the default `list-panes` template, then drop the layout exception in `windows_list_windows_default_format_matches_except_the_layout`.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-26 · P3 · Copy mode position indicator and copy formats differ from tmux

- **Area:** Copy mode
- **Where:** `src/server/render.rs` copy-mode branch, `src/server.rs` `render_copy_mode_position` and format expansion
- **Problem:** On an attached client, tmux 3.8 draws `HH:MM [0/n]` on the first row (the time of the top line); tm draws `[0/n]` only. `#{copy_cursor_y}` is the screen row in tmux (7 on an 8-row pane) and the history-absolute row in tm (30). `#{scroll_position}` is empty outside a mode in tmux and `0` in tm.
- **Recommendation:** Port `copy-mode-position-format` with `top_line_time`, make `copy_cursor_y` viewport-relative, and print nothing for `scroll_position` outside a mode, each with a differential probe.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-27 · P3 · Attached base screen differs from tmux after the client resizes the window

- **Area:** Rendering
- **Where:** `src/server.rs` client attach resize and status rendering
- **Problem:** A session created at 40x8 and attached by a 60x10 client shows 7 of the last output rows in tm and 8 in tmux, and `set-option -g status-left MARK` renders `MARK 1:sh` in tm and `MARK1:sh` in tmux (tm pads the left status).
- **Recommendation:** The left-status padding is fixed (H2). Fix the resize row loss: when a window with output history grows, tmux pulls more rows from history. `ResizeOfScrolledWindow` in `tests/tmux_histories.rs` stops generating the shape.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-28 · P3 · choose-tree, choose-buffer and choose-client are client modes in tm

- **Area:** Modes
- **Where:** `src/server.rs` tree, buffer and client modes
- **Problem:** tm has no `choose-window` command (it exits 1 with `unknown command`; tmux 3.8 opens tree mode with the windows collapsed). tmux 3.8 puts these modes on the target pane (`#{pane_in_mode}` is 1, no client needed) with `(n)` shortcut lines and a template run at the selection. tm opens its own list on an attached client, renders different text, and C6c therefore rejects `-F`, `-f`, `-O`, `-r`, `-k`, `-h`, `-G`, `-N`, `-Z`, `-K`, `-s`, `-w`, `-y`, `-i` and the template.
- **Recommendation:** Rebuild the modes on the pane-mode model with the tmux line format, then re-enable the flags one at a time with raw-PTY differential tests.
- **Fix with:** reference-parity
- **Effort:** L

### TMUX-30 · P3 · A window moved to a session of another size is resized to it

- **Area:** Layout
- **Where:** `src/server.rs` `relink_window`, `break_pane`, `reflow_session`
- **Problem:** tm sizes every window to its session, so `move-window`, `swap-window` and `break-pane` between detached sessions of different sizes resize the moved window. tmux keeps the window's size until a client attaches.
- **Recommendation:** Give a window its own size and resize it only for attached clients, with a differential history of cross-session moves between sessions of different sizes. `tests/tmux_histories.rs` `Exclusion::SessionSizeVariation` stops generating them.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-31 · P3 · Malformed targets are parsed differently from tmux

- **Area:** Targets
- **Where:** `src/server.rs` `resolve_session_index`, `resolve_window_target`, `resolve_pane_target`
- **Problem:** tm splits `a.b.c` at the last dot where tmux splits at the first, strips a leading `=` from error text, accepts `::` as a session, reads `a:b:c` and `zz:zz.zz` as a session named `a:b:c` or `zz:zz.zz`, resolves a bare `-` or `+` to a different window than tmux, and words `@`, `@x`, and `..` errors for a different object (`can't find pane: @x` against tmux's `can't find window: @x`).
- **Recommendation:** Replace the three resolvers with one parser that follows tmux's `cmd_find_target` grammar, with a differential probe per malformed shape. `tests/tmux_histories.rs` `Exclusion::MalformedTargetGrammar` lists the shapes it stops generating.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-32 · P3 · A relative window slot places new and moved windows differently

- **Area:** Windows
- **Where:** `src/server.rs` `relink_window`, `new_window`, `break_pane`
- **Problem:** `new-window`, `move-window` and `break-pane` with a `+N` or `-N` slot (for example `move-window -a -s c:x -t c:+`) moves window `x` after the window at `+`; tmux leaves it at index 2 where tm moves it to 3, because tmux resolves a `+N` or `-N` target to an index without a window and does not shuffle.
- **Recommendation:** Treat an offset target that names no window like an absent index in `relink_window`, with a differential probe for `-a` and `-b` with `+N` and `-N`. `tests/tmux_histories.rs` `Exclusion::RelativeWindowPlacement` stops generating the shape; the relative targets also leave other window state (such as the last-window flag) different afterwards.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-33 · P3 · A SIGKILLed client leaves its terminal in raw mode and the alternate screen

- **Area:** Clients
- **Where:** `src/client.rs` terminal setup and restore
- **Problem:** tmux's server owns the client's tty, so after `kill -9` of an attached client the server resets the alternate screen, bracketed paste, mouse modes and termios. tm's client restores its own terminal and cannot when killed.
- **Recommendation:** Pass the tty descriptor to the server, or have the server write the restore sequence and termios to the client's tty on connection loss; cover it with the raw-PTY `KillClientRendering` history.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-34 · P3 · Windows that no client displays are resized

- **Area:** Layout
- **Where:** `src/server.rs` `resize_session`
- **Problem:** tm resizes every window of a session to its client; tmux 3.8 resizes only the displayed window of an attached session and leaves other windows at their size until they are selected.
- **Recommendation:** Resize the active window on attach and resize, and the newly selected window on selection, then drop the `UnattachedWindowSize` exclusion in `tests/tmux_histories.rs`.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-35 · P3 · Two clients of different sizes on one session are drawn differently

- **Area:** Rendering
- **Where:** `src/server.rs` attach sizing, `src/server/render.rs` attach drawing
- **Problem:** With `window-size latest`, tmux draws a client larger than the window with a filler area and a client smaller than the window cropped; tm draws neither.
- **Recommendation:** Render the window at its size inside the client, with tmux's filler and crop rules, and drop the `SharedSessionClientSizes` exclusion.
- **Fix with:** reference-parity
- **Effort:** L

### TMUX-37 · P3 · Resizing a window with several panes divides the space differently

- **Area:** Layout
- **Where:** `src/model.rs` layout resize
- **Problem:** When a client attach or resize changes the size of a window with two or more panes, tm and tmux round the pane rows or columns differently (a 3-pane column at 9 rows is 2/1/4 in tm and 2/2/3 in tmux).
- **Recommendation:** Redistribute the change over siblings as tmux's `layout_resize` does (see TMUX-15), and drop the `ResizeOfSplitWindow` exclusion.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-44 · P3 · resize-window is not implemented

- **Area:** Commands
- **Where:** `src/command.rs`
- **Problem:** tmux 3.8 has `resize-window` (`-x`, `-y`, `-A`, `-D`, `-U`, `-L`, `-R`); tm has no such command, so a detached session cannot be resized without an attached client. `tests/tmux_unicode_history.rs` resizes through attached raw-PTY clients instead.
- **Recommendation:** Add the command with the `window-size` option semantics and a differential test of each flag.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-45 · P3 · A window target given as a pane id is rejected

- **Area:** Targeting
- **Where:** `src/server.rs` `resolve_window_target`
- **Problem:** tmux 3.8 resolves a `%<pane id>` window target to the window holding that pane, so `kill-window -t %1` succeeds. tm exits 1 with `can't find window: %1`, while `display-message -t %1` accepts the same pane id.
- **Recommendation:** Resolve a `%` window target through the pane's window, and add a differential probe for each window-targeting command.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-46 · P3 · The status window list omits a window that overflows the line

- **Area:** Status
- **Where:** `src/server.rs` status rendering
- **Problem:** On a 30-column client in a session with four windows, tmux 3.8 draws `(b) 1:sh 2:inpane 3:sleep 4:i>`, truncating the last window with `>`; tm draws `(b) 1:sh 2:inpane 3:sleep` and drops the fourth window. Seen as a screen difference in attached history seed 33 before the in-pane shell window was shortened.
- **Recommendation:** Reproduce on the raw-PTY runner with a differential screen test, then truncate the overflowing window entry as tmux does.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-47 · P3 · Short format aliases are not expanded in window names

- **Area:** Formats
- **Where:** `src/server.rs` `rename_window`, `new_window`
- **Problem:** `rename-window '#S-#I'` names the window `#S-#I` in tm and `S-1` in tmux 3.8, and `new-window -n '#S-x'` likewise. The command prompt (`prefix r`) takes the same path. The long forms (`#{session_name}`) expand in both.
- **Recommendation:** Expand the single-letter aliases (`#S`, `#I`, `#W`, `#P`, `#F`, `#H`, `#h`, `#D`, `#T`) in the shared format expander and cover `rename-window`, `rename-session`, `new-window -n` and `new-session -s` with differential probes.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-49 · P3 · Copy-mode search prompt and formats differ

- **Area:** Modes
- **Where:** `src/copy_mode.rs` prompt, `src/server.rs` pane formats
- **Problem:** After `C-s` and `o` in copy mode tmux 3.8 draws `(search down) o` on the pane's last row and `[0/0] (3 results)` at the top right; tm draws `(search) o` on the status row and `[0/0]`. `#{search_present}` is unset in tm, `#{copy_cursor_word}` is empty where tmux gives the word, and `#{selection_present}` is 1 in tm for a zero-width selection where tmux gives 0.
- **Recommendation:** Move the prompt to the pane, count the matches, and add the formats, each with a raw-PTY differential test.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-60 · P3 · server.rs holds 20k lines in one module and one impl

- **Area:** Architecture
- **Where:** `src/server.rs:1902` and `:15139` (`impl ServerState`), `src/server.rs:11434` (`execute_request_inner`), `src/server.rs:15240-19966` (inline `mod tests`), `src/server/render.rs` (extracted draw/encoder)
- **Problem:** 54% of the 36,836 source lines are still in one file (19,966 in `server.rs`), so every change, review and conflict lands there, and helpers such as `copy_source_parser` are reused across unrelated paths without an owner (TMUX-58 and TMUX-59 grew that way). TS1 moved the attach draw and encoder to `src/server/render.rs` and TS6 added `src/server/observe.rs`; remaining clusters in `server.rs` are attached input and mouse (about 2736-3940), choose modes (about 4056-6240), prompt execution (about 4909-5240), buffers, options and environment (about 6505-7264), window and layout commands (new_window at 2181; about 7573-9350), rendering helpers (about 10407-11390), the PTY reader (about 12069-12225) and the format engine (from 12270).
- **Recommendation:** Move `mod tests` to `server/tests.rs` and the format engine to `server/format.rs`; rendering already lives in `server/render.rs`; child modules keep access to private `ServerState` fields, so the state needs no redesign.
- **Fix with:** none
- **Effort:** M

### TMUX-61 · P3 · Option defaults and precedence live at each reader

- **Area:** Config
- **Where:** `src/options.rs:24-28`, `src/config.rs:4`, `src/server.rs:3974-3983`, `src/server.rs:6783`, `src/server.rs:10496`, `src/server.rs:10631-10632`, `src/server.rs:10694-10695`, `src/client.rs:384-390`, `src/client.rs:507-514`, `src/client.rs:528-535`
- **Problem:** Options are `HashMap<String, String>`; `OptionSpec` has no default, so defaults for options outside `COMPILED_OPTIONS` are `unwrap_or` literals at read sites (the scrollbar style default appears twice, at `server.rs:10632` and `:10695`), and parsing repeats at each read. Precedence differs: the copy-mode scrollbar hit test reads window then global options (`server.rs:3974-3983`), while rendering reads pane, window, global through `effective_pane_option` (`server.rs:10496`), so a `set -p pane-scrollbars-style` draws a bar the mouse does not hit. The client derives terminal setup from compiled `terminal-features` in three places (`client.rs:384`, `:508`, `:529`) while the daemon renders with the live option (whether the sequences diverge in practice is unproven).
- **Recommendation:** Give `OptionSpec` a default, resolve through one effective-option function with typed accessors, and have the client take terminal features from the daemon on attach.
- **Fix with:** single-source-of-truth
- **Effort:** L

### TMUX-62 · P3 · A daemon crash leaves no trace, and the log truncates before the flock

- **Area:** Operability
- **Where:** `src/main.rs:4`, `src/lib.rs:30-31`, `src/server.rs:207-250`, `src/server.rs:268-283`
- **Problem:** Panics abort and daemon stderr goes to /dev/null with no panic hook, so a crash loses every session and its message. The log is truncated at each start before the flock (`DaemonLog::create` at `server.rs:214` in `run_daemon` before `run_daemon_inner` takes the lock at `:283`), so a racing second start truncates a live daemon's log. Non-UTF-8 argv aborts the client (SIGABRT, rc 134 from `std::env::args()` at `main.rs:4`).
- **Recommendation:** Install a panic hook that writes to the daemon log, open the log after the flock and in append mode, and read argv with args_os.
- **Fix with:** error-model
- **Effort:** S

### TMUX-64 · P3 · Pane spawn allocates after fork and leaks on partial failure

- **Area:** Concurrency
- **Where:** `src/pty.rs:73-175`, `src/pty.rs:323-394`
- **Problem:** The multithreaded daemon's child still allocates (`CString::new` for `TERM`, and on macOS a `Vec` of environment names) and calls `clearenv`/`setenv` after `fork`, which is not async-signal-safe (a musl deadlock is unproven). `chdir` and `exec` failures exit 127 silently. If `try_clone` or the writer-thread spawn fails after `fork`, the child is not killed or reaped and its slave descriptor leaks, and a concurrent `Command::spawn` can still inherit a pane master between `openpty` and `set_cloexec`.
- **Recommendation:** Build `TERM` and all environment strings before `fork`, remove allocations from `child_setup`, close the `openpty`/`set_cloexec` race, report `chdir`/`exec` failures through a CLOEXEC pipe, and unwind partial setup with a guard.
- **Fix with:** lifecycle-concurrency
- **Effort:** M

### TMUX-65 · P3 · Protocol requests admit combinations the commands forbid

- **Area:** Types
- **Where:** `src/protocol.rs:340-346`, `src/command.rs:1125-1132`, `src/protocol.rs:211-220`, `src/server.rs:8462-8531`, `src/server.rs:11253-11261`
- **Problem:** `OptionFlags` is four independent bools, so exclusive scopes combine and `table_for_name` picks one silently (whether tmux rejects the combinations is unproven). `ResizePane` carries six optional strings that are parsed and rejected only during execution, so a later invalid value leaves an earlier resize applied, and zoom silently discards the other fields. `Size` is now bounded in private constructors, so the zero-size concern is resolved.
- **Recommendation:** Use an `OptionScope` enum plus a `global` flag, and parse resize amounts in `src/command.rs` into an enum (`Zoom` or `Resize`).
- **Fix with:** make-invalid-states-unrepresentable
- **Effort:** M

### TMUX-66 · P3 · Builds do not pass --locked

- **Area:** Build
- **Where:** `Makefile:10`, `Dockerfile:109-156`, `.github/workflows/release.yml:86-131`
- **Problem:** No Makefile target, Dockerfile step or workflow uses `--locked` or `--frozen`, so a build can rewrite `Cargo.lock` silently, including through the crates.io source replacement in `.cargo/config.toml:6-10`.
- **Recommendation:** Add `--locked` to the cargo macro in the Makefile.
- **Fix with:** none
- **Effort:** S

### TMUX-67 · P3 · Recheck terminal test helpers against the pinned ptytest

- **Area:** Dependencies
- **Where:** `Cargo.lock`, `tests/support/{pty_reap,raw_pty,parity}.rs`
- **Problem:** The lock already uses vt100 0.18.1, laputa-ptytest 0.5.0 and rustybench 0.6.0. The pinned ptytest accepts intermediate-byte escapes with protocol validation disabled and tolerates disappearing Linux procfs entries, but the older reap retry remains. The differential runner also answers DA1 and observes termios and raw effects; acceptance of `ESC ( B` alone does not replace those duties.
- **Recommendation:** Check the reap wrapper's removal on Linux; keep the raw differential runner until its DA1, termios and raw-effect observations have equivalents. Change grid exceptions only when a differential test against pinned tmux 3.8 proves the old observation changed.
- **Fix with:** none
- **Effort:** M

### TMUX-72 · P3 · Linux CI failure in commands_from_a_killed_pane_fall_back_like_the_reference is unexplained (was DSLP-7)

- **Area:** Test reliability · Linux
- **Where:** tests/tmux_targeting.rs:142; .github/workflows/ci.yml (ubuntu-26.04-arm)
- **Problem:** The base push CI run 43983198066 failed on Ubuntu in this test (tm's in-pane output did not finish within six seconds); macOS passed and the log does not give the cause. It did not reproduce on macOS arm64 at base 6cf0b94 during full test runs. No runtime defect is established.
- **Recommendation:** On a Linux arm64 host, run cargo test --test tmux_targeting commands_from_a_killed_pane_fall_back_like_the_reference 50 times, capture the pane and daemon log on failure, and decide between a fixture wait and a runtime defect. Accept: root cause named, and a test or fix lands.
- **Fix with:** root-cause
- **Effort:** M

### TMUX-73 · P3 · Attached client's unterminated SGR mouse prefix grows daemon memory without bound (was DSLP-9)

- **Area:** Input
- **Where:** src/server.rs feed_client_mouse, ClientState.mouse_buffer
- **Problem:** After input begins with ESC [ < the daemon appends every byte to mouse_buffer until an M or m arrives; real reports are under 20 bytes. With mouse on, a PTY-attached client sending ESC [ < then 64 MiB of '1' increased daemon RSS from 4.7 MiB to 117 MiB, and it continued growing.
- **Recommendation:** Cap the buffer at a small multiple of the longest valid report (for example 32 bytes) and flush the bytes as ordinary input when it overflows, as an invalid prefix already is. Accept: a unit test that feeds 1 MiB after ESC [ < and asserts the buffer stays at the cap and the bytes reach the pane; make test and make lint.
- **Fix with:** lifecycle-concurrency
- **Effort:** S

### TMUX-74 · P3 · Daemon log and lock files follow symlinks: truncation and chmod of the target (was DSLP-10)

- **Area:** Socket sidecars
- **Where:** src/server.rs DaemonLog::create and DaemonLog::write rotation, run_daemon_inner lock file
- **Problem:** The .log and .lock sidecars are opened without O_NOFOLLOW and then chmodded by path. With $D/s.sock.log a symlink to a file, tm -S $D/s.sock new-session -d overwrote that file with the daemon log; with $D/s.sock.lock a symlink to a mode 644 file, the target became mode 600. It matters when -S names a path in a shared writable directory; the default directory is private.
- **Recommendation:** Open both sidecars with O_CREAT|O_NOFOLLOW and mode 0600, set permissions through the open descriptor, and reopen the log for rotation the same way, refusing a symlink with a clear error. Accept: socket_permissions tests that a symlinked .log and .lock are refused and their targets unchanged; make test and make lint.
- **Fix with:** os-boundaries
- **Effort:** S

### TMUX-75 · P3 · Oversized control sequence recovery test flakes in CI (was DSLP-26)

- **Area:** Test reliability · terminal
- **Where:** tests/terminal_bounds.rs:92
- **Problem:** CI has intermittently failed oversized_control_sequences_recover_at_the_next_boundary; the cause is not established. The test waits for a pane to emit and process over one megabyte before a deadline, so a timeout alone does not distinguish fixture timing from parser failure.
- **Recommendation:** Reproduce on the affected CI platform with pane output and daemon diagnostics on failure; identify the cause and fix the fixture or runtime with a regression test.
- **Fix with:** root-cause
- **Effort:** M

### TMUX-76 · P3 · External stop signal parity test flakes in CI (was DSLP-27)

- **Area:** Test reliability · parity
- **Where:** tests/tmux_lifecycle_rows.rs:63
- **Problem:** CI has intermittently failed external_stop_signal_suspends_tm_and_is_ignored_by_tmux; the cause and failing observation are not established. Signal delivery and screen transitions are asynchronous.
- **Recommendation:** Reproduce on the affected CI platform with signal and terminal-state diagnostics; identify the cause and fix the fixture or runtime with a regression test.
- **Fix with:** root-cause
- **Effort:** M

### TMUX-77 · P3 · Malformed protocol message rejection lacks direct coverage

- **Area:** Protocol tests
- **Where:** `src/protocol.rs` decoder and protocol tests
- **Problem:** Client and server message decoders reject unknown tags, invalid booleans, invalid UTF-8 and truncated fields. Direct assertions exist for trailing frame data (`protocol.rs:2467`), unknown request tags (`protocol.rs:2567`), frame-size limits (`protocol.rs:2451`) and observation malformed frames (`protocol/observation.rs:219`), but not for unknown client/server message tags, invalid booleans, invalid UTF-8 or truncated request/client/server fields.
- **Recommendation:** Add focused malformed-frame tests for client and server tags, invalid booleans, invalid UTF-8 and representative truncated fields; verify that each rejection is observable.
- **Fix with:** test-audit
- **Effort:** M

### TMUX-78 · P3 · Test coverage and mutation gaps remain unmeasured

- **Area:** Testing
- **Where:** src/protocol.rs, src/server.rs, tests/support and integration suites
- **Problem:** Systematic coverage and mutation analysis of protocol, server, terminal, input and parity tests was not performed because the relevant tools were unavailable; ambiguous targeting and request dispatch coverage remains unmeasured.
- **Recommendation:** On a suitable host, inspect coverage and run bounded mutation checks across these contracts, then address meaningful surviving gaps.
- **Fix with:** test-audit
- **Effort:** L

### TMUX-80 · P3 · Full verification costs and Linux fixture fixes need qualification

- **Area:** Verification
- **Where:** Makefile, tests/tmux_cli_flags.rs and docs/testing.md
- **Problem:** Quiet-host cold and warm test and lint costs remain unqualified; the pane fixture fixes were verified on macOS but not rerun on Linux ARM. The current integration branch full gate is not established.
- **Recommendation:** On suitable quiet hosts measure the test and lint costs, run the affected pane fixtures on Linux ARM, and establish the full integration gate.
- **Fix with:** none
- **Effort:** M

### TMUX-81 · P3 · Preserve pipe-pane output within a bounded backlog

- **Area:** Pipe lifecycle and concurrency
- **Where:** `src/server.rs` `PanePipe`, `PipeHelper`, `pipe_pane`, and `spawn_reader`
- **Problem:** A stalled helper causes tm to close the saturated pipe while tmux 3.8 keeps buffering. The staged 3 MB producer reached its tail on both; tmux delivered the full backlog when released, while the bounded close policy discarded it.
- **Recommendation:** Preserve ordered, lossless delivery within explicit per-pipe and daemon-wide byte limits, without blocking ingest. Close only the affected pipe on overflow. Release the charge and wake the writer on close without signalling the helper. Reap helpers without holding up the daemon. Verify every lifecycle row below against the pinned reference, including a dead pane respawned while output is pending and a killed pane in a grouped session; never signal a process group after reaping its owner.
- **Fix with:** lifecycle-concurrency and reference-parity
- **Effort:** L

| Event | tmux 3.8 server endpoint | Queued output | Helper |
| --- | --- | --- | --- |
| `pipe-pane` close | Closes immediately | Discards unwritten bytes | Left running |
| `pipe-pane` replace | Closes old endpoint and opens a new socketpair | Discards old unwritten bytes; subsequent output goes to the new pipe | Old helper left running; starts a new helper |
| `kill-pane` | Closes with pane destruction | Discards unwritten bytes | Left running |
| `respawn-pane` | Keeps an open endpoint; does not reopen a closed pipe | Retains pending bytes and appends new pane output | Keeps the same helper |
| Natural pane exit | Closes after draining, before removing the pane or leaving it dead | Drains in order | Left running, with EOF after the data |

The helper reads stdin from a Unix socketpair. Bytes already accepted by the
socket remain readable before EOF. tmux reaps the helper after it exits, even
if it outlives the pipe. Reference: `cmd-pipe-pane.c` (close, replace, and
write callback), `window.c` (destroy readiness and teardown), `server-fn.c`
(pane kill and exit), `spawn.c` (respawn), and `server.c` (child reaping).

### TMUX-84 · P3 · Render the scrolled source in cross-pane copy mode

- **Area:** Copy mode
- **Where:** `src/server.rs` `CopySourceView`, `src/server/render.rs` copy-mode branch
- **Problem:** In the TS5 PTY baseline, `copy-mode -s SOURCE -t S` followed by `history-top` moved the copy position to `[9963/9963]` but the attached client still drew `ROW09964` instead of the oldest row. The action updates the source parser's offset, but `CopySourceView` resets it on drop and the renderer reads the source at its current offset. The ordinary-copy workload uses another producer in the same daemon; it does not qualify this variant.
- **Recommendation:** Have the renderer use the logical copy viewport without mutating the source. Cover scrolling both directions in an attached target and compare with pinned tmux 3.8.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-85 · P3 · Terminal version output omits the maintainer footer

- **Area:** Owned-tool CLI
- **Where:** `src/lib.rs`; `src/help.rs`; `tests/help.rs`; https://github.com/joshuarli/usr/blob/728d4a2b/dotfiles/base/.agents/standards/design-cli.md#owned-tools
- **Problem:** `tm --version` prints its version without the maintainer footer that the owned-tool contract asks for on a terminal.
- **Recommendation:** On a terminal, end the version output with the maintainer footer once. Keep the redirected output as it is, because scripts read it. Test both on a PTY and redirected.
- **Acceptance:** A PTY test and a redirected test cover the version output, and the next release prints it.
- **Fix with:** none
- **Effort:** S

### TMUX-14 · P4 · Last pane is a single slot, not tmux's history

- **Area:** Panes
- **Where:** `src/model.rs:939` (`Window.last_pane`), `src/server.rs` pane selection
- **Problem:** After cross-window pane moves, tm keeps one previous pane per window; tmux 3.8 keeps a stack, so `select-pane -l` can pick a different pane after a moved or killed pane.
- **Recommendation:** Replace the slot with a per-window recency list and add a differential history in H2.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-19 · P4 · pipe-pane -I and strftime expansion are missing

- **Area:** Commands
- **Where:** `src/command.rs` `parse_pipe_pane`, `src/server.rs` `pipe_pane`
- **Problem:** `-I` (command output into the pane) is rejected, and the command is expanded with `#{}` formats but not with strftime escapes as tmux's `format_expand_time` does.
- **Recommendation:** Read the helper's stdout into the pane and expand time escapes, with differential probes.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-21 · P4 · Choose modes treat the filter result "false" as false

- **Area:** Buffers
- **Where:** `src/server.rs` `build_buffer_entries` (`:5952`), `build_client_entries` (`:6023`), `tree_filter_matches` (`:6195`), `format_true` (`:13912`)
- **Problem:** The choose-buffer, choose-tree, and choose-client filters treat an expanded filter of `false` as false; tmux 3.8 treats only an empty string and `0` as false. `format_true` now implements tmux's rule for list-windows, list-panes and kill-pane, and `list-buffers -f` now follows tmux, but the three choose filters still inline the old check.
- **Recommendation:** Use `format_true` in the three choose filters and add a differential probe with a filter that expands to `false`.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-23 · P4 · The t/f/ time modifier differs from tmux

- **Area:** Formats
- **Where:** `src/server.rs` `format_time_modifier` (`:13490`)
- **Problem:** With `@ts` set to `1000000000`, `display-message -p '#{t/f/%%Y:@ts}'` prints `2001` in tm and the current year in tmux 3.8, and `#{t/f/%%Y:#{@ts}}` prints `2001` in tm and `1000000000` in tmux. `tests/tmux_core_compat.rs` now asserts the current year for the single-percent `#{t/f/%Y:@ts}`, which matches tmux because `display-message` runs `strftime` over the whole message first; the two forms above still have no reference comparison.
- **Recommendation:** Probe the forms above against pinned tmux 3.8 and port `format_modifiers` time handling; keep the exact assertion for the single-percent form.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-25 · P4 · window_flags lacks the activity, silence, and marked flags

- **Area:** Formats
- **Where:** `src/server.rs` `window_printable_flags`
- **Problem:** tm reports `*`, `-`, `!`, and `Z` for `#{window_flags}` and `#{window_raw_flags}`; tmux 3.8 also reports `#` (activity), `~` (silence), and `M` (marked pane), and escapes `#` in `window_flags`.
- **Recommendation:** Add the flags when tm tracks activity, silence, and the marked window, with a differential probe per flag.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-36 · P4 · Last window is a single slot, not tmux's stack

- **Area:** Windows
- **Where:** `src/model.rs` `last_window`
- **Problem:** When the current window of a session with two or more windows is removed (for example a window created, selected, and then exited), tmux returns to the window before it and keeps the older window as the last window; tm clears the last window.
- **Recommendation:** Replace the slot with a recency list, like TMUX-14, and drop the `WindowRemovalFromHistoryStack` exclusion.
- **Fix with:** reference-parity
- **Effort:** M

### TMUX-48 · P4 · Ctrl+Shift+letter in a legacy pane reaches it as a control character

- **Area:** Input
- **Where:** `src/server.rs` pane key encoder
- **Problem:** With the pane not requesting extended keys, the client bytes `ESC [ 105 ; 6 u` (Ctrl+Shift+i) reach the pane as `0x09` in tm and as `I` in tmux 3.8.
- **Recommendation:** Follow `input_key_vt10x` and tmux's key parsing for Ctrl+Shift letters, with a differential probe over the whole letter range.
- **Fix with:** reference-parity
- **Effort:** S

### TMUX-69 · P4 · NewSession.detached is unused by the server

- **Area:** Dead code
- **Where:** `src/server.rs:11440-11442`, `src/command.rs:160`, `src/command.rs:175-202`, `src/client.rs:33-39`, `src/protocol.rs:17-29`, `src/protocol.rs:396-409`, `src/protocol.rs:980-993`, `src/model.rs:16-20`
- **Problem:** The server ignores `NewSession.detached` (`detached: _` at `server.rs:11442`); the client already has the fact in `InvocationSpec.attach` (and still matches the request field at `client.rs:33-39`). `Size::default()` now exists (`model.rs:16`), but the 80x24 default is still written literally in `command.rs:167`, `server.rs:7553` and `terminal.rs:584`.
- **Recommendation:** Drop the field at the next protocol change and use `Size::default()` at the remaining literal 80x24 sites.
- **Fix with:** delete
- **Effort:** S

### TMUX-70 · P4 · Every build reports version 0.0.0

- **Area:** Operability
- **Where:** `Cargo.toml:3`, `src/help.rs:241-243`, `.github/workflows/release.yml:152`, `Makefile:56-60`
- **Problem:** `tm -V` prints `tm 0.0.0` for every build; the only build identity is the `release-<sha>` tag, so an operator cannot tell which binary or protocol a daemon runs, and `make install` keeps no previous binary to roll back to.
- **Recommendation:** Embed the git SHA and protocol version in `-V` output.
- **Fix with:** none
- **Effort:** S

### TMUX-79 · P4 · Dependency and binary size audits remain unperformed

- **Area:** Dependencies
- **Where:** Cargo.toml and Cargo.lock
- **Problem:** Dependency usage and binary size were not assessed with cargo-machete, cargo-udeps or debloat because those tools were unavailable; compiler warnings alone do not establish a package-wide result.
- **Recommendation:** Run suitable dependency and size analysis on a supported host and investigate actionable findings.
- **Fix with:** none
- **Effort:** M

### TMUX-83 · P4 · Match unsupported time directives across libc implementations

- **Area:** Format parity
- **Where:** `src/server.rs` `format_strftime`
- **Problem:** Unsupported conversions such as `%Q` produce empty output with musl and are preserved literally by pinned tmux 3.8 on glibc. TMUX-82 retries rejected unterminated directives, not unknown conversion specifiers.
- **Recommendation:** Establish the reference behavior across supported hosts before normalizing unsupported directives. Keep valid platform-specific directives and their arguments intact.
- **Fix with:** reference-parity
- **Effort:** S

