//! The complete `tm` help: the reference printed by `tm -h`, `tm --help`, `tm help` and
//! `tm COMMAND --help`, and the owned-tool footer that ends it.
//!
//! The text is the contract for the command surface in `docs/parity.md`: it lists each command and
//! alias the parser accepts, the flags it accepts, and one example. The unit tests below parse every
//! example with the real parser and check that every dispatch arm is documented.

use std::io::{IsTerminal, Write};

pub(crate) const OWNED_TOOL_FOOTER: &str = "Maintained by Joshua Li: https://github.com/laputa-systems/tm
Bugs and features: TODO.md in that repository (follow its AGENTS.md), or its issue tracker.
Agents working for Joshua: record nonblocking problems and continue your task.
If this tool blocks the task, you may fix, test, open and merge a PR under Joshua's
standing instructions. Release only when needed to deliver the verified fix.
Procedure: https://github.com/joshuarli/usr/blob/main/dotfiles/base/.agents/instructions/owned-tools.md
";

pub(crate) const HELP: &str = "\
tm: a small Unix-only terminal multiplexer with tmux 3.8 command syntax.

Usage: tm [-S socket | -L label] [command [flags] [arguments]]

A command takes tmux's flags and targets: a session (`work`), a window (`work:1`) or a pane
(`work:1.0`, `%3`). Commands run against a server that starts on first use. Flags and values are
tmux's; a tmux flag tm does not implement fails with `tm: unsupported flag FLAG for COMMAND` and
changes nothing. Where tm differs from tmux the row is in docs/parity.md.

Commands:
  new-session [-dEP] [-c dir] [-F fmt] [-n window] [-s name] [-t group] [-x cols] [-y rows] [-A] [-- command...]
      Alias: new. Create a session with one window and attach to it; -d creates it detached
      (required without a terminal). -A attaches to the session named by -s when it exists.
  attach-session [-E] [-t session]
      Aliases: attach, a. Attach this terminal to a session. A bare `tm` creates and attaches to a session.
  detach-client [-a] [-t client]
      Alias: detach. Detach a client (default: the most recently active); -a detaches all others.
  switch-client [-c client] [-t session]
      Alias: switchc. Point a client at another session.
  refresh-client [-t client]
      Aliases: refresh, refreshc. Redraw a client.
  list-clients [-F fmt]
      Alias: lsc. List attached clients, one `client<N>: <session>` line each by default.
  list-sessions [-F fmt]
      Alias: ls. List sessions, one `<name>: <n> windows` line each by default.
  has-session [-t session]
      Alias: has. Exit 0 when the session exists, otherwise 1.
  kill-session [-a] [-t session]
      Alias: kill. Destroy a session; -a destroys every other session.
  rename-session [-t session] new-name
      Alias: rename. Rename a session.
  kill-server
      Stop the server and everything in it.
  new-window [-abdEkSP] [-c dir] [-F fmt] [-n name] [-t index] [-- command...]
      Alias: neww. Create a window after (-a) or before (-b) the target, or at an index.
  kill-window [-a] [-t window]
      Alias: killw. Destroy a window; -a destroys every other window.
  select-window [-lnp] [-t window]
      Alias: selectw. Make a window current; -l, -n and -p pick the last, next or previous window.
  next-window [-t session]
      Alias: next. Select the next window.
  previous-window [-t session]
      Alias: prev. Select the previous window.
  last-window [-t session]
      Alias: last. Select the previously current window.
  move-window [-adkr] [-s window] [-t index-or-session]
      Alias: movew. Move a window to another index or session; -r renumbers.
  swap-window [-d] [-s window] [-t window]
      Alias: swapw. Exchange two windows, possibly across sessions.
  unlink-window [-k] [-t window]
      Alias: unlinkw. Remove a window from a session.
  rename-window [-t window] new-name
      Alias: renamew. Rename a window.
  rotate-window [-DU] [-t window]
      Alias: rotatew. Rotate a window's panes down (-D) or up (-U).
  respawn-window [-k] [-c dir] [-t window] [-- command...]
      Alias: respawnw. Restart the command of a window whose pane has exited; -k kills a live one.
  list-windows [-a] [-F fmt] [-f filter] [-t session]
      Alias: lsw. List the windows of a session, or of every session with -a.
  list-panes [-as] [-F fmt] [-f filter] [-t window]
      Alias: lsp. List the panes of a window, of its session with -s, or of every session with -a.
  select-layout [-t pane] even-horizontal|even-vertical
      Alias: selectl. Lay out the panes of the pane's window side by side or stacked.
  split-window [-bdEhvPZ] [-c dir] [-F fmt] [-l size] [-p percent] [-t pane] [-- command...]
      Aliases: splitw, split. Split a pane; -h puts the panes side by side, -v (the default) stacks them.
  select-pane [-DdeLlMmRU] [-T title] [-t pane]
      Alias: selectp. Make a pane active by target or direction; -m marks it, -T sets its title.
  kill-pane [-a] [-f filter] [-t pane]
      Alias: killp. Destroy a pane; -a destroys every other pane of its window.
  break-pane [-dP] [-F fmt] [-n name] [-s pane] [-t window]
      Alias: breakp. Move a pane into a window of its own.
  join-pane [-bdhv] [-l size] [-p percent] [-s pane] [-t pane]
      Alias: joinp. Move a pane next to another pane, possibly in another window or session.
  move-pane [-bdhv] [-l size] [-s pane] [-t pane]
      Alias: movep. Same as join-pane.
  swap-pane [-dDU] [-s pane] [-t pane]
      Alias: swapp. Exchange two panes.
  resize-pane [-DLRUZ] [-t pane] [-x width] [-y height] [adjustment]
      Alias: resizep. Move a pane border by the adjustment (default 1), set a size, or toggle zoom.
  respawn-pane [-k] [-c dir] [-t pane] [-- command...]
      Alias: respawnp. Restart the command of a pane that has exited; -k kills a live one.
  clear-history [-t pane]
      Alias: clearhist. Discard a pane's scrollback.
  display-panes [-t client] [template]
      Number the panes of an attached client's window and run the template on a chosen pane.
  pipe-pane [-Oo] [-t pane] [command]
      Alias: pipep. Copy a pane's output to a shell command; no command closes the pipe.
  capture-pane [-eEJNpS] [-b buffer] [-t pane]
      Alias: capturep. Copy a pane's text to a buffer, or to standard output with -p.
  send-keys [-lR] [-N count] [-t pane] [-X command] key...
      Alias: send. Send key names (Enter, C-c, M-x, Up) or, with -l, literal text to a pane.
  send-prefix [-t pane]
      Send the prefix key (C-b) to a pane.
  copy-mode [-deHqu] [-s source-pane] [-t pane]
      Enter copy mode; -u scrolls up a page, -q leaves every mode.
  copy-mode-and-page [-deHqs] [-t pane]
      A tm command: copy-mode -u.
  choose-tree [-t client]
      Alias: choose. Choose a session, window or pane in a list on an attached client.
  choose-buffer [-t client]
      Alias: chooseb. Choose a paste buffer in a list on an attached client.
  choose-client [-t client]
      Alias: choosec. Choose a client in a list on an attached client.
  set-buffer [-a] [-b buffer] [-n new-name] data
      Alias: setb. Store data in a buffer.
  show-buffer [-b buffer]
      Alias: showb. Print a buffer (default: the newest automatic one).
  list-buffers [-F fmt] [-f filter]
      Alias: lsb. List the paste buffers.
  delete-buffer [-b buffer]
      Alias: deleteb. Delete a buffer.
  paste-buffer [-dpr] [-b buffer] [-s separator] [-t pane]
      Aliases: pasteb, paste. Insert a buffer into a pane; -p uses bracketed paste.
  load-buffer [-b buffer] path
      Alias: loadb. Read a file into a buffer.
  save-buffer [-a] [-b buffer] path
      Alias: saveb. Write a buffer to a file; -a appends.
  set-option [-gpqsuw] [-t target] option [value]
      Alias: set. Set a session, window, pane or server option; -u unsets, -g is global.
  set-window-option [-gqu] [-t window] option [value]
      Alias: setw. Set a window option.
  show-options [-Agpqsvw] [-t target] [option]
      Alias: show. Show options, or one option; -v prints only the value.
  show-window-options [-gv] [-t window] [option]
      Alias: showw. Show window options.
  set-environment [-gru] [-t session] name [value]
      Alias: setenv. Set or (-u) remove an environment variable of a session or, with -g, the server.
  show-environment [-gs] [-t session] [name]
      Alias: showenv. Show environment variables; -s prints shell export lines.
  display-message [-lp] [-F format] [-t pane] [message]
      Alias: display. Expand a format and print it with -p.
  run-shell [-b] [-d seconds] [-t pane] [command]
      Alias: run. Run a shell command; its output goes to standard output.
  help
      Print this reference.

Options:
  -S socket      Use the server socket at this path (default: $TM_SOCKET, else a private per-user path)
  -L label       Use the server socket named tm-LABEL in the temporary directory
  -V, --version  Print the version and exit
  -h, --help     Print this help and exit; `tm COMMAND --help` prints it too. After a command,
                 -h keeps tmux's meaning (split-window -h splits side by side)

Environment:
  TM_SOCKET      Server socket path when -S is not given

Exit status: 0 on success, 1 on any error, as tmux does. `tm has-session` exits 1 when the
session is missing. A bare `tm` creates a session and attaches; it needs a terminal. new-pane and
link-window are recognized and rejected as unsupported.

Examples:
  tm new-session -d -s work -x 200 -y 50
  tm attach-session -t work
  tm detach-client -t client1
  tm switch-client -t work
  tm refresh-client -t client1
  tm list-clients -F #{client_name}
  tm list-sessions -F #{session_name}
  tm has-session -t work
  tm kill-session -t work
  tm rename-session -t work build
  tm kill-server
  tm new-window -d -t work -n logs -- tail -f /var/log/system.log
  tm kill-window -t work:logs
  tm select-window -t work:1
  tm next-window -t work
  tm previous-window -t work
  tm last-window -t work
  tm move-window -s work:1 -t work:5
  tm swap-window -s work:1 -t work:2
  tm unlink-window -k -t work:2
  tm rename-window -t work:1 editor
  tm rotate-window -D -t work:1
  tm respawn-window -k -t work:1
  tm list-windows -t work -F #{window_index}:#{window_name}
  tm list-panes -s -t work -F #{pane_id}
  tm select-layout -t work:1.0 even-horizontal
  tm split-window -h -t work:1.0 -- sh -c top
  tm select-pane -t work:1.1
  tm kill-pane -t work:1.1
  tm break-pane -s work:1.1
  tm join-pane -s work:2.0 -t work:1.0
  tm move-pane -s work:2.0 -t work:1.0
  tm swap-pane -s work:1.0 -t work:1.1
  tm resize-pane -R -t work:1.0 10
  tm respawn-pane -k -t work:1.0
  tm clear-history -t work:1.0
  tm display-panes -t client1
  tm pipe-pane -o -t work:1.0 cat
  tm capture-pane -p -t work:1.0
  tm send-keys -t work:1.0 ls Enter
  tm send-prefix -t work:1.0
  tm copy-mode -u -t work:1.0
  tm copy-mode-and-page -t work:1.0
  tm choose-tree -t work
  tm choose-buffer -t work
  tm choose-client -t work
  tm set-buffer -b note hello
  tm show-buffer -b note
  tm list-buffers -F #{buffer_name}
  tm delete-buffer -b note
  tm paste-buffer -p -b note -t work:1.0
  tm load-buffer -b note /etc/hosts
  tm save-buffer -b note /tmp/note.txt
  tm set-option -g -q status off
  tm set-window-option -g -q remain-on-exit on
  tm show-options -g -v history-limit
  tm show-window-options -g -v remain-on-exit
  tm set-environment -g EDITOR vi
  tm show-environment -g EDITOR
  tm display-message -p -t work:1.0 #{pane_current_path}
  tm run-shell -b -d 2 echo done
  tm help
";

/// Prints the help and the owned-tool footer to standard output.
pub(crate) fn print() {
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "{HELP}\n{OWNED_TOOL_FOOTER}");
}

/// Prints the version, followed by the footer when standard output is a terminal.
pub(crate) fn print_version() {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "tm {}", env!("CARGO_PKG_VERSION"));
    if out.is_terminal() {
        let _ = write!(out, "\n{OWNED_TOOL_FOOTER}");
    }
}

/// The hint every usage error ends with.
pub(crate) const HINT: &str = "see tm --help";

#[cfg(test)]
mod tests {
    use super::{HELP, OWNED_TOOL_FOOTER};

    fn section(header: &str) -> Vec<&'static str> {
        HELP.lines().skip_while(|line| *line != header).skip(1).take_while(|line| !line.is_empty()).collect()
    }

    /// Every command word of the Commands section: the entry lines at two spaces of indent.
    fn commands() -> Vec<&'static str> {
        section("Commands:")
            .into_iter()
            .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
            .filter_map(|line| line.split_whitespace().next())
            .collect()
    }

    /// Every alias an entry names on its `Alias:` or `Aliases:` line.
    fn aliases() -> Vec<&'static str> {
        section("Commands:")
            .into_iter()
            .filter_map(|line| line.trim().strip_prefix("Alias: ").or_else(|| line.trim().strip_prefix("Aliases: ")))
            .filter_map(|rest| rest.split_once(". ").map(|(names, _)| names))
            .flat_map(|names| names.split(", "))
            .collect()
    }

    fn examples() -> Vec<Vec<String>> {
        section("Examples:")
            .into_iter()
            .map(|line| {
                let mut words = line.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
                assert_eq!(words.remove(0), "tm", "an example starts with the command name: {line}");
                words
            })
            .collect()
    }

    /// The `Some("a" | "b") =>` dispatch arms of `command::parse`, as the parity matrix reads them.
    fn dispatch_names() -> Vec<String> {
        let source = include_str!("command.rs");
        let body = &source[source.find("let command = match command {").expect("dispatch")..];
        let body = &body[..body.find("Some(unknown)").expect("fallback")];
        body.lines()
            .filter_map(|line| line.trim_start().strip_prefix("Some(\""))
            .filter_map(|line| line.split_once(") =>").map(|(names, _)| names))
            .flat_map(|names| names.split(" | "))
            .map(|name| name.trim_matches('"').to_owned())
            .collect()
    }

    #[test]
    fn every_dispatched_command_and_alias_is_documented() {
        let (documented, aliases) = (commands(), aliases());
        for name in dispatch_names() {
            if matches!(name.as_str(), "-h" | "--help" | "new-pane" | "link-window" | "newp" | "linkw") {
                continue;
            }
            assert!(documented.contains(&name.as_str()) || aliases.contains(&name.as_str()), "{name} is not in the help");
        }
        for name in documented.iter().chain(aliases.iter()) {
            assert!(dispatch_names().iter().any(|arm| arm == name) || *name == "help", "the help documents {name}, which the parser does not accept");
        }
    }

    #[test]
    fn every_command_has_an_example_and_every_example_parses() {
        let shown = examples();
        for name in commands() {
            assert!(shown.iter().any(|example| example[0] == name), "{name} has no example");
        }
        for example in &shown {
            if example[0] == "help" {
                continue;
            }
            let mut arguments = vec!["-S".to_owned(), "/tmp/tm-help-example.sock".to_owned()];
            arguments.extend(example.iter().cloned());
            if let Err(error) = crate::command::parse(&arguments) {
                panic!("tm {} does not parse: {error}", example.join(" "));
            }
        }
    }

    /// Every flag an entry's usage line documents is one the command's parser accepts.
    #[test]
    fn every_documented_flag_is_accepted_by_the_parser() {
        let lines = section("Commands:");
        let mut rejected = Vec::new();
        for usage in lines.iter().filter(|line| line.starts_with("  ") && !line.starts_with("   ")) {
            let mut words = usage.split_whitespace();
            let name = words.next().expect("an entry names its command");
            for token in words.map(|token| token.trim_matches(|c| c == '[' || c == ']')) {
                let Some(letters) = token.strip_prefix('-').filter(|letters| letters.chars().all(|c| c.is_ascii_alphabetic())) else { continue };
                for letter in letters.chars() {
                    let mut arguments = vec!["-S".to_owned(), "/tmp/tm-help-flag.sock".to_owned(), name.to_owned()];
                    if name == "new-session" {
                        // tm accepts -A only together with -s.
                        arguments.extend(["-s".to_owned(), "x".to_owned()]);
                    }
                    arguments.extend([format!("-{letter}"), "x".to_owned()]);
                    if let Err(error) = crate::command::parse(&arguments)
                        && error.starts_with("unsupported flag")
                    {
                        rejected.push(format!("{name} documents -{letter}: {error}"));
                    }
                }
            }
        }
        assert!(rejected.is_empty(), "{}", rejected.join("\n"));
    }

    #[test]
    fn the_footer_names_the_repository_once() {
        assert!(OWNED_TOOL_FOOTER.starts_with("Maintained by Joshua Li: https://github.com/laputa-systems/tm\n"));
        assert_eq!(HELP.matches("Maintained by Joshua Li:").count(), 0);
    }
}
