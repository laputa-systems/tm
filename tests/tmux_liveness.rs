#![cfg(unix)]

#[path = "support/parity.rs"]
#[allow(dead_code)]
mod parity;

use std::fs::File;
use std::os::fd::FromRawFd;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

#[path = "support/raw_pty.rs"]
#[allow(dead_code)]
mod raw_pty;

use parity::{Mux, Scratch};
use raw_pty::RawClient;

fn create_session(mux: &Mux, name: &str, command: &str) {
    mux.ok(&[
        "new-session",
        "-d",
        "-s",
        name,
        "-x",
        "40",
        "-y",
        "8",
        "--",
        "sh",
        "-c",
        command,
    ]);
}

fn assert_responsive(mux: &Mux, label: &str) {
    let started = Instant::now();
    mux.ok(&["display-message", "-p", "-t", "S", "responsive"]);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{label} blocked commands for {:?}",
        started.elapsed()
    );
}

fn wait_for_path(path: &Path, deadline: Duration) -> bool {
    let deadline = Instant::now() + deadline;
    while Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    path.exists()
}

fn wait_for_file_contents(path: &Path, expected: &str, deadline: Duration) -> bool {
    let deadline = Instant::now() + deadline;
    while Instant::now() < deadline {
        if std::fs::read_to_string(path).ok().as_deref() == Some(expected) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    std::fs::read_to_string(path).ok().as_deref() == Some(expected)
}

#[test]
fn foreground_run_shell_releases_the_state_lock() {
    let scratch = Scratch::new("liveness-run-shell");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "S", "sleep 30");
    create_session(&tm, "OTHER", "sleep 30");
    let marker = scratch.root().join("run-shell.done");
    let command = format!("sleep 1; printf done > {}", marker.display());
    let mut child = tm
        .command(&["run-shell", "--", &command])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn run-shell");
    std::thread::sleep(Duration::from_millis(100));
    assert_responsive(&tm, "foreground run-shell");
    assert!(tm.ok(&["has-session", "-t", "OTHER"]).is_empty());
    assert!(wait_for_path(&marker, Duration::from_secs(5)));
    assert!(child.wait().expect("run-shell status").success());

    let marker = scratch.root().join("run-shell-target.done");
    let command = format!("sleep 1; printf done > {}", marker.display());
    let mut child = tm
        .command(&["run-shell", "-t", "S", "--", &command])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn targeted run-shell");
    std::thread::sleep(Duration::from_millis(100));
    assert_responsive(&tm, "targeted run-shell");
    assert!(wait_for_path(&marker, Duration::from_secs(5)));
    assert!(child.wait().expect("targeted run-shell status").success());
}

#[test]
fn nonreading_pipe_pane_does_not_block_commands() {
    let scratch = Scratch::new("liveness-pipe");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "S", "read line; yes X | head -c 3000000; sleep 30");
    tm.ok(&["pipe-pane", "-t", "S", "--", "sleep 30"]);
    tm.ok(&["send-keys", "-t", "S", "go", "Enter"]);
    std::thread::sleep(Duration::from_millis(300));
    assert_responsive(&tm, "nonreading pipe-pane");
    create_session(&tm, "OTHER", "sleep 30");
    assert!(tm.ok(&["has-session", "-t", "OTHER"]).is_empty());
}

#[test]
fn nonreading_pipe_pane_does_not_stop_its_producer() {
    let scratch = Scratch::new("pipe-producer");
    for (mux, name) in [(Mux::reference(&scratch, "ref"), "ref"), (Mux::tm(&scratch, "tm"), "tm")] {
        let gate = scratch.root().join(format!("{name}-read"));
        let output = scratch.root().join(format!("{name}-output"));
        create_session(&mux, "S", "stty -echo; printf 'READY\\n'; read line; head -c 3000000 /dev/zero | tr '\\000' X; printf '\\nTAIL\\n'; sleep 30");
        mux.capture_until("S", "READY", Duration::from_secs(3));
        let helper = format!(
            "i=0; while [ ! -f '{}' ]; do [ \"$i\" -lt 150 ] || exit 1; i=$((i+1)); sleep 0.1; done; exec cat > '{}'",
            gate.display(), output.display()
        );
        mux.ok(&["pipe-pane", "-t", "S", "--", &helper]);
        mux.ok(&["send-keys", "-t", "S", "go", "Enter"]);
        mux.capture_until("S", "TAIL", Duration::from_secs(5));
        assert_eq!(mux.body(&["display-message", "-p", "-t", "S", "#{pane_pipe}"]), "1");
        std::fs::write(&gate, []).expect("release buffered pipe");
        let expected = "X".repeat(3_000_000) + "\r\nTAIL\r\n";
        assert!(wait_for_file_contents(&output, &expected, Duration::from_secs(5)));
    }
}

#[test]
fn stalled_pipe_pane_closes_at_the_buffer_limit_without_stalling_its_producer() {
    let scratch = Scratch::new("pipe-limit");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "S", "stty -echo; printf 'READY\\n'; read line; head -c 12000000 /dev/zero | tr '\\000' X; printf '\\nTAIL\\n'; sleep 30");
    tm.capture_until("S", "READY", Duration::from_secs(3));
    tm.ok(&["pipe-pane", "-t", "S", "--", "exec sleep 30"]);
    tm.ok(&["send-keys", "-t", "S", "go", "Enter"]);
    tm.capture_until("S", "TAIL", Duration::from_secs(5));
    assert_eq!(tm.body(&["display-message", "-p", "-t", "S", "#{pane_pipe}"]), "0");
}

#[test]
fn killing_panes_releases_stalled_pipe_backlog() {
    let scratch = Scratch::new("pipe-reclaim");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "anchor", "sleep 60");
    let gate = scratch.root().join("read");
    let script = "stty -echo; printf 'READY\\n'; read line; head -c 7900000 /dev/zero | tr '\\000' X; printf '\\nTAIL\\n'; sleep 60";
    for index in 0..10 {
        let output = scratch.root().join(format!("out{index}"));
        create_session(&tm, "S", script);
        tm.capture_until("S", "READY", Duration::from_secs(3));
        let helper = format!(
            "i=0; while [ ! -f '{}' ]; do [ \"$i\" -lt 300 ] || exit 1; i=$((i+1)); sleep 0.1; done; exec cat > '{}'",
            gate.display(), output.display()
        );
        tm.ok(&["pipe-pane", "-t", "S", "--", &helper]);
        tm.ok(&["send-keys", "-t", "S", "go", "Enter"]);
        tm.capture_until("S", "TAIL", Duration::from_secs(5));
        assert_eq!(tm.body(&["display-message", "-p", "-t", "S", "#{pane_pipe}"]), "1", "pipe {index} ran out of capacity");
        if index == 9 {
            std::fs::write(&gate, []).expect("release pipe helpers");
            let expected = "X".repeat(7_900_000) + "\r\nTAIL\r\n";
            assert!(wait_for_file_contents(&output, &expected, Duration::from_secs(5)));
        }
        tm.ok(&["kill-pane", "-t", "S"]);
    }
}

#[test]
fn pipe_pane_delivers_pending_output_after_pty_eof() {
    let scratch = Scratch::new("pipe-eof");
    for mux in [Mux::reference(&scratch, "ref"), Mux::tm(&scratch, "tm")] {
        let pipe = start_stalled_pipe(&mux);
        exit_piped_pane(&mux);
        mux.ok(&["has-session", "-t", "S"]);
        pipe.release();
        pipe.assert_output(pipe.original_output());
        let deadline = Instant::now() + Duration::from_secs(5);
        while mux.run(&["has-session", "-t", "S"]).status.success() {
            assert!(Instant::now() < deadline, "pane was not removed after draining");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

struct StalledPipe {
    gate: std::path::PathBuf,
    output: std::path::PathBuf,
    done: std::path::PathBuf,
}

impl StalledPipe {
    fn release(&self) {
        std::fs::write(&self.gate, []).expect("release pipe helper");
    }

    fn original_output(&self) -> String {
        "X".repeat(3_000_000) + "\r\nTAIL\r\n"
    }

    fn read_output(&self) -> String {
        assert!(wait_for_path(&self.done, Duration::from_secs(5)), "helper did not survive to read EOF: {:?}", self.done);
        std::fs::read_to_string(&self.output).expect("read pipe output")
    }

    fn assert_output(&self, expected: String) {
        let actual = self.read_output();
        assert_eq!(actual.len(), expected.len(), "{:?}", self.output);
        assert!(actual == expected, "pipe output differed: {:?}", self.output);
    }

    fn assert_truncated(&self) {
        let actual = self.read_output();
        assert!(!actual.is_empty(), "no kernel-buffered bytes survived close");
        assert!(actual.len() < 3_000_000 && self.original_output().starts_with(&actual));
    }
}

fn start_stalled_pipe(mux: &Mux) -> StalledPipe {
    let root = mux.socket().parent().expect("socket directory");
    let pipe = StalledPipe {
        gate: root.join("read"),
        output: root.join("out"),
        done: root.join("done"),
    };
    let ready = root.join("helper-ready");
    create_session(mux, "anchor", "sleep 30");
    create_session(mux, "S", "stty -echo; printf 'READY\\n'; read line; head -c 3000000 /dev/zero | tr '\\000' X; printf '\\nTAIL\\n'; read line; [ \"$line\" != more ] || printf 'NEW\\n'");
    mux.capture_until("S", "READY", Duration::from_secs(3));
    let helper = format!(
        "touch '{ready}'; i=0; while [ ! -f '{gate}' ]; do [ \"$i\" -lt 150 ] || exit 1; i=$((i+1)); sleep 0.1; done; cat > '{out}' && touch '{done}'",
        ready = ready.display(), gate = pipe.gate.display(), out = pipe.output.display(), done = pipe.done.display(),
    );
    mux.ok(&["pipe-pane", "-t", "S", "--", &helper]);
    assert!(wait_for_path(&ready, Duration::from_secs(3)));
    mux.ok(&["send-keys", "-t", "S", "Enter"]);
    mux.capture_until("S", "TAIL", Duration::from_secs(5));
    assert_eq!(mux.body(&["display-message", "-p", "-t", "S", "#{pane_pipe}"]), "1");
    pipe
}

fn exit_piped_pane(mux: &Mux) {
    let pid = mux.body(&["display-message", "-p", "-t", "S", "#{pane_pid}"])
        .parse::<libc::pid_t>().expect("pane pid");
    mux.ok(&["send-keys", "-t", "S", "Enter"]);
    let deadline = Instant::now() + Duration::from_secs(5);
    // SAFETY: signal 0 only checks whether this positive pid exists.
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(Instant::now() < deadline, "pane child was not reaped");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn pipe_pane_close_discards_backlog_but_leaves_helper_running() {
    let scratch = Scratch::new("pipe-close");
    for mux in [Mux::reference(&scratch, "ref"), Mux::tm(&scratch, "tm")] {
        let pipe = start_stalled_pipe(&mux);
        mux.ok(&["pipe-pane", "-t", "S"]);
        assert_eq!(mux.body(&["display-message", "-p", "-t", "S", "#{pane_pipe}"]), "0");
        pipe.release();
        pipe.assert_truncated();
    }
}

#[test]
fn pipe_pane_replace_discards_old_backlog_and_routes_new_output() {
    let scratch = Scratch::new("pipe-replace");
    for mux in [Mux::reference(&scratch, "ref"), Mux::tm(&scratch, "tm")] {
        let pipe = start_stalled_pipe(&mux);
        let new_output = pipe.output.with_extension("new");
        let helper = format!("exec cat > '{}'", new_output.display());
        mux.ok(&["pipe-pane", "-t", "S", "--", &helper]);
        assert_eq!(mux.body(&["display-message", "-p", "-t", "S", "#{pane_pipe}"]), "1");
        pipe.release();
        pipe.assert_truncated();
        mux.ok(&["send-keys", "-t", "S", "more", "Enter"]);
        assert!(wait_for_file_contents(&new_output, "NEW\r\n", Duration::from_secs(5)));
    }
}

#[test]
fn kill_pane_discards_backlog_but_leaves_helper_running() {
    let scratch = Scratch::new("pipe-kill");
    for mux in [Mux::reference(&scratch, "ref"), Mux::tm(&scratch, "tm")] {
        let pipe = start_stalled_pipe(&mux);
        mux.ok(&["kill-pane", "-t", "S"]);
        assert!(!mux.run(&["has-session", "-t", "S"]).status.success());
        pipe.release();
        pipe.assert_truncated();
    }
}

#[test]
fn respawn_pane_keeps_a_stalled_pipe_and_delivers_both_incarnations() {
    let scratch = Scratch::new("pipe-respawn");
    for mux in [Mux::reference(&scratch, "ref"), Mux::tm(&scratch, "tm")] {
        let pipe = start_stalled_pipe(&mux);
        mux.ok(&["set-option", "-g", "remain-on-exit", "on"]);
        exit_piped_pane(&mux);
        mux.ok(&["respawn-pane", "-k", "-t", "S", "--", "sh", "-c", "printf 'NEW\\n'"]);
        pipe.release();
        pipe.assert_output(pipe.original_output() + "NEW\r\n");
        assert_eq!(mux.body(&["display-message", "-p", "-t", "S", "#{pane_dead}:#{pane_pipe}"]), "1:0");
    }
}

#[test]
fn copy_pipe_child_does_not_block_commands() {
    let scratch = Scratch::new("liveness-copy-pipe");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "S", "printf 'first line\\nsecond line\\n'; sleep 30");
    tm.capture_until("S", "second line", Duration::from_secs(3));
    let marker = scratch.root().join("copy-pipe.txt");
    tm.ok(&["copy-mode", "-t", "S"]);
    tm.ok(&["send-keys", "-t", "S", "-X", "history-top"]);
    let command = format!("sleep 1; cat > {}", marker.display());
    tm.ok(&[
        "send-keys",
        "-t",
        "S",
        "-X",
        "copy-pipe-line",
        "--",
        &command,
    ]);
    assert_responsive(&tm, "copy-pipe child");
    assert!(
        wait_for_file_contents(&marker, "first line", Duration::from_secs(5)),
        "copy-pipe output: {:?}",
        std::fs::read_to_string(&marker)
    );
}

#[test]
fn nonreading_pane_keeps_ordered_input_without_drops() {
    let scratch = Scratch::new("liveness-pane-input");
    let tm = Mux::tm(&scratch, "tm");
    let output = scratch.root().join("pane-input.bin");
    let input = scratch.root().join("input.bin");
    let payload = (0..200_000u32)
        .map(|index| b'a' + (index % 26) as u8)
        .collect::<Vec<_>>();
    std::fs::write(&input, &payload).expect("write pane input");
    let total = payload.len() + 4;
    create_session(
        &tm,
        "S",
        &format!(
            "sleep 1; stty raw -echo; printf RAW_READY\\n; sleep 1; head -c {} > {}; printf done > {}.done; sleep 30",
            total,
            output.display(),
            output.display()
        ),
    );
    create_session(&tm, "OTHER", "sleep 30");
    tm.capture_until("S", "RAW_READY", Duration::from_secs(5));
    tm.ok(&["load-buffer", "-b", "large", input.to_str().expect("path")]);
    tm.ok(&["paste-buffer", "-b", "large", "-t", "S"]);
    tm.ok(&["send-keys", "-l", "-t", "S", "TAIL"]);
    assert_responsive(&tm, "nonreading pane input");
    assert!(tm.ok(&["has-session", "-t", "OTHER"]).is_empty());
    assert!(wait_for_path(
        Path::new(&format!("{}.done", output.display())),
        Duration::from_secs(10)
    ));
    let received = std::fs::read(&output).expect("pane input output");
    assert_eq!(received.len(), payload.len() + 4);
    assert!(received.starts_with(&payload));
    assert!(received.ends_with(b"TAIL"));
}

#[test]
fn a_stalled_attach_client_does_not_block_other_sessions() {
    let scratch = Scratch::new("liveness-slow-client");
    let tm = Mux::tm(&scratch, "tm");
    create_session(
        &tm,
        "S",
        "stty -echo; echo READY; read -r line; seq 1 100000; echo SAME_PANE_DONE; sleep 30",
    );
    create_session(&tm, "OTHER", "stty -echo; echo READY; read -r line; echo OTHER_PANE_DONE; sleep 30");
    let timeout = Duration::from_secs(5);
    for target in ["S", "OTHER"] {
        assert!(tm.capture_until(target, "READY", timeout).contains("READY"));
    }
    let mut master = -1;
    let mut slave = -1;
    // SAFETY: openpty initializes both descriptors on success; the test owns
    // the returned master and slave until the child is reaped.
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    // SAFETY: both descriptors were initialized by the successful openpty.
    let master_file = unsafe { File::from_raw_fd(master) };
    let slave_input = unsafe { File::from_raw_fd(slave) };
    let slave_output = slave_input.try_clone().expect("clone attach pty");
    let slave_error = slave_input.try_clone().expect("clone attach pty");
    let mut child = tm
        .command(&["attach-session", "-t", "S"])
        .stdin(Stdio::from(slave_input))
        .stdout(Stdio::from(slave_output))
        .stderr(Stdio::from(slave_error))
        .spawn()
        .expect("spawn stalled attach client");
    let _master_file = master_file;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let clients = tm.ok(&["list-clients", "-F", "#{client_name}"]);
        if !clients.trim().is_empty() || Instant::now() >= deadline {
            assert!(!clients.trim().is_empty(), "attach client did not register");
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    tm.ok(&["send-keys", "-t", "S", "Enter"]);
    tm.ok(&["send-keys", "-t", "OTHER", "Enter"]);
    assert_responsive(&tm, "stalled attach client");
    assert!(tm.ok(&["has-session", "-t", "OTHER"]).is_empty());
    let same_pane = tm.capture_until("S", "SAME_PANE_DONE", timeout);
    let other_pane = tm.capture_until("OTHER", "OTHER_PANE_DONE", timeout);
    let _ = child.kill();
    let _ = child.wait();
    assert!(same_pane.contains("SAME_PANE_DONE"), "{same_pane:?}");
    assert!(other_pane.contains("OTHER_PANE_DONE"), "{other_pane:?}");
}

#[test]
fn pane_programs_start_with_default_signal_dispositions() {
    let scratch = Scratch::new("liveness-sigign");
    let tm = Mux::tm(&scratch, "tm");
    let output = scratch.root().join("sigign.txt");
    #[cfg(target_os = "linux")]
    let command = format!(
        "sed -n 's/^SigIgn:[[:space:]]*//p' /proc/self/status > {0}.tmp; mv {0}.tmp {0}; sleep 30",
        output.display()
    );
    #[cfg(not(target_os = "linux"))]
    let command = format!("kill -13 $$; printf survived > {}", output.display());
    create_session(&tm, "S", &command);
    #[cfg(target_os = "linux")]
    {
        assert!(wait_for_path(&output, Duration::from_secs(5)));
        assert_eq!(
            std::fs::read_to_string(&output).expect("sigign").trim(),
            "0000000000000000"
        );
    }
    #[cfg(not(target_os = "linux"))]
    {
        assert!(!wait_for_path(&output, Duration::from_millis(1000)));
        assert_ne!(
            tm.outcome(&["has-session", "-t", "S"]).status,
            parity::ExitStatus::Code(0)
        );
    }
}

#[test]
fn out_of_range_session_sizes_are_rejected_like_tmux() {
    let scratch = Scratch::new("liveness-size");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "S", "sleep 30");
    for (arguments, message) in [
        (["-x", "65536"], "width too large"),
        (["-x", "0"], "width too small"),
        (["-y", "65536"], "height too large"),
        (["-y", "0"], "height too small"),
        (["-x", "wide"], "width invalid"),
    ] {
        let mut command = vec!["new-session", "-d", "-s", "BAD"];
        command.extend(arguments);
        let outcome = tm.outcome(&command);
        assert_ne!(outcome.status, parity::ExitStatus::Code(0), "{arguments:?}");
        assert!(
            String::from_utf8_lossy(&outcome.stderr).contains(message),
            "{arguments:?}: {:?}",
            String::from_utf8_lossy(&outcome.stderr)
        );
    }
    assert_responsive(&tm, "rejected sizes");
    assert!(tm.ok(&["has-session", "-t", "S"]).is_empty());
}

#[test]
fn the_largest_session_size_keeps_one_pane_grid_affordable() {
    let scratch = Scratch::new("liveness-area");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "S", "sleep 30");
    tm.ok(&["new-session", "-d", "-s", "BIG", "-x", "10000", "-y", "10000", "--", "sleep", "30"]);
    assert_eq!(
        tm.body(&["display-message", "-p", "-t", "BIG", "#{window_width}x#{window_height}"]),
        "10000x400"
    );
    assert_responsive(&tm, "largest session");
    assert!(tm.ok(&["has-session", "-t", "S"]).is_empty());
}

fn process_has_exited(pid: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat
                .rsplit(')')
                .next()
                .is_some_and(|rest| rest.trim_start().starts_with('Z')),
            Err(_) => true,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let Ok(pid) = pid.parse::<libc::pid_t>() else {
            return true;
        };
        let signalled = unsafe { libc::kill(pid, 0) };
        signalled != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }
}

fn wait_for_exit(pid: &str, deadline: Duration) -> bool {
    let deadline = Instant::now() + deadline;
    while Instant::now() < deadline {
        if process_has_exited(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    process_has_exited(pid)
}

#[test]
fn a_daemon_exits_after_its_last_session_when_the_socket_file_is_gone() {
    let scratch = Scratch::new("liveness-socket-removed");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "S", "sleep 1");
    let pid = tm.ok(&["display-message", "-p", "-t", "S", "#{pid}"]).trim().to_owned();
    std::fs::remove_file(tm.socket()).expect("remove socket file");
    assert!(
        wait_for_exit(&pid, Duration::from_secs(5)),
        "daemon {pid} stayed alive after its last session ended"
    );
}

#[test]
fn a_daemon_exits_on_sigterm_when_the_socket_file_is_gone() {
    let scratch = Scratch::new("liveness-socket-removed-term");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "S", "sleep 30");
    let pid = tm.ok(&["display-message", "-p", "-t", "S", "#{pid}"]).trim().to_owned();
    std::fs::remove_file(tm.socket()).expect("remove socket file");
    // SAFETY: signalling the daemon pid reported by the daemon under test.
    assert_eq!(unsafe { libc::kill(pid.parse().expect("pid"), libc::SIGTERM) }, 0);
    assert!(
        wait_for_exit(&pid, Duration::from_secs(5)),
        "daemon {pid} ignored SIGTERM"
    );
}

#[test]
fn prompted_run_shell_does_not_block_other_commands() {
    let scratch = Scratch::new("liveness-prompt-run-shell");
    let tm = Mux::tm(&scratch, "tm");
    tm.ok(&[
        "new-session", "-d", "-s", "S", "-x", "40", "-y", "10", "-c",
        scratch.root().to_str().expect("path"), "--", "sh", "-c", "printf 'PANE_READY\\n'; sleep 30",
    ]);
    let marker = scratch.root().join("prompted.done");
    let mut client = RawClient::spawn(&tm, "tm", &["attach-session", "-t", "S"], 10, 40);
    client.wait_for_text("PANE_READY", Duration::from_secs(5));
    client.write(b"\x01");
    std::thread::sleep(Duration::from_millis(100));
    client.write(b"/");
    client.write(format!("run-shell \"sleep 2; touch {}\"", marker.display()).as_bytes());
    client.wait_for_text("run-shell", Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(300));
    client.write(b"\r");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!marker.exists(), "prompt did not start run-shell before the check");
    let started = Instant::now();
    tm.ok(&["list-sessions"]);
    tm.ok(&["display-message", "-p", "x"]);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "commands blocked for {:?} while a prompted run-shell ran",
        started.elapsed()
    );
    assert!(
        wait_for_path(&marker, Duration::from_secs(6)),
        "screen: {:?}",
        client.screen_text()
    );
}

fn resident_kib(pid: &str) -> u64 {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string(format!("/proc/{pid}/status"))
            .expect("read daemon status")
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .and_then(|value| value.trim().trim_end_matches("kB").trim().parse().ok())
            .expect("VmHWM line")
    }
    #[cfg(not(target_os = "linux"))]
    {
        let output = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", pid])
            .output()
            .expect("run ps for daemon rss");
        assert!(output.status.success(), "ps failed for {pid}");
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<u64>()
            .expect("ps rss value")
    }
}

#[test]
fn run_shell_output_does_not_accumulate_in_the_daemon() {
    let scratch = Scratch::new("liveness-run-shell-memory");
    let tm = Mux::tm(&scratch, "tm");
    create_session(&tm, "S", "sleep 30");
    let pid = tm.ok(&["display-message", "-p", "-t", "S", "#{pid}"]).trim().to_owned();
    let baseline = resident_kib(&pid);
    let marker = scratch.root().join("flood.done");
    let flood = format!("head -c 400000000 /dev/zero; touch {}", marker.display());
    tm.ok(&["run-shell", "-b", "--", &flood]);
    assert!(wait_for_path(&marker, Duration::from_secs(30)));
    let output = tm.ok(&["run-shell", "--", "head -c 400000000 /dev/zero"]);
    assert!(output.len() <= 2 * 1024 * 1024, "foreground output was {} bytes", output.len());
    let growth = resident_kib(&pid).saturating_sub(baseline);
    assert!(growth < 64 * 1024, "daemon resident size grew by {growth} KiB");
}
