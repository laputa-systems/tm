#![cfg(unix)]

#[path = "support/parity.rs"]
#[allow(dead_code)]
mod parity;

use parity::{Mux, Scratch};
use ptytest::{CommandSpec, ProtocolProfile, PtyTest, Scenario, Size, TestEnv};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};
use tm::observation::{Observer, Termination};

const WAIT: Duration = Duration::from_secs(5);

fn open(mux: &Mux, pane: u64, schema: u32, cursor: Option<&[u8]>) -> UnixStream {
    let mut socket = UnixStream::connect(mux.socket()).unwrap();
    socket.set_read_timeout(Some(WAIT)).unwrap();
    socket.write_all(&[15, 0, 77, 84]).unwrap();
    let mut version = [0; 4];
    socket.read_exact(&mut version).unwrap();
    assert_eq!(version, [15, 0, 77, 84]);
    let mut request = vec![57];
    request.extend_from_slice(&pane.to_le_bytes());
    request.extend_from_slice(&schema.to_le_bytes());
    request.push(u8::from(cursor.is_some()));
    if let Some(cursor) = cursor {
        request.extend_from_slice(cursor);
    }
    request.push(0);
    socket.write_all(&(request.len() as u32).to_le_bytes()).unwrap();
    socket.write_all(&request).unwrap();
    socket
}

fn frame(socket: &mut UnixStream) -> Vec<u8> {
    let mut length = [0; 4];
    socket.read_exact(&mut length).unwrap();
    let mut bytes = vec![0; u32::from_le_bytes(length) as usize];
    socket.read_exact(&mut bytes).unwrap();
    bytes
}

fn relay_frame(from: &mut UnixStream, to: &mut UnixStream) -> Vec<u8> {
    let bytes = frame(from);
    to.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
    to.write_all(&bytes).unwrap();
    bytes
}

fn drain_snapshot(socket: &mut UnixStream) -> Vec<u8> {
    let begin = frame(socket);
    assert_eq!(begin[0], 2);
    assert_eq!(begin.len(), 61);
    let cursor = &begin[1..53];
    loop {
        let message = frame(socket);
        if message[0] == 4 {
            assert_eq!(&message[1..53], cursor);
            break;
        }
        assert_eq!(message[0], 3);
    }
    cursor.to_vec()
}

fn advance_until(observer: &mut Observer, marker: &str) {
    let deadline = Instant::now() + WAIT;
    while !observer.summary().contains(marker) {
        assert!(Instant::now() < deadline, "observer did not receive {marker}");
        assert!(observer.advance().unwrap());
    }
}

fn fixture(mux: &Mux) -> u64 {
    mux.ok(&[
        "new-session", "-d", "-s", "S",
        "-x", "40", "-y", "6", "--", env!("CARGO_BIN_EXE_tm-pty-fixture"),
    ]);
    assert!(mux.capture_until("S", "VT_FIXTURE_READY", WAIT).contains("VT_FIXTURE_READY"));
    mux.body(&["display-message", "-p", "-t", "S", "#{pane_id}"])
        .strip_prefix('%').unwrap().parse().unwrap()
}

#[test]
fn two_observers_keep_local_state_while_attached_input_and_queries_work() {
    let scratch = Scratch::new("pstream");
    let mux = Mux::tm(&scratch, "m");
    let pane = fixture(&mux);
    mux.ok(&["send-keys", "-t", "S", "scroll", "Enter"]);
    assert!(mux.capture_until("S", "SCROLL_23", WAIT).contains("SCROLL_23"));
    let scenario = Scenario::new("attached with pane observers").unwrap()
        .command(CommandSpec::new(mux.binary()).args(["-S", mux.socket().to_str().unwrap(), "attach", "-t", "S"]))
        .size(Size::new(40, 6).unwrap())
        .environment(TestEnv::hermetic().unwrap())
        .protocol_profile(ProtocolProfile::xterm_minimal_v1());
    let mut tui = PtyTest::spawn(scenario).unwrap();
    tui.wait_for_screen(tui.deadline(WAIT), "attached", |screen| screen.contains("SCROLL_23")).unwrap();
    let clients = mux.body(&["list-clients", "-F", "#{client_session}:#{client_width}:#{client_height}"]);
    let mut a = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    let mut b = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    assert_eq!(a.summary(), b.summary());
    a.scroll_to(24);
    a.select((0, 0), (0, 2));
    b.select((1, 0), (1, 4));
    assert_ne!(a.summary(), b.summary());
    assert_ne!(a.selected_text(), b.selected_text());
    let selection = a.selected_text();
    b.scroll_to(5);
    assert_eq!(a.selected_text(), selection);
    assert_eq!(clients, mux.body(&["list-clients", "-F", "#{client_session}:#{client_width}:#{client_height}"]));
    a.scroll_to(0);
    b.scroll_to(0);
    tui.send_text(tui.deadline(WAIT), "stream-query\n").unwrap();
    tui.wait_for_screen(tui.deadline(WAIT), "one reply", |screen| screen.contains("STREAM_REPLY:1:7")).unwrap();
    advance_until(&mut a, "STREAM_REPLY:1:7");
    advance_until(&mut b, "STREAM_REPLY:1:7");
    a.reconnect(mux.socket(), WAIT).unwrap();
    tui.send_text(tui.deadline(WAIT), "input\n").unwrap();
    tui.wait_for_screen(tui.deadline(WAIT), "attached input", |screen| screen.contains("INPUT_ACK")).unwrap();
    advance_until(&mut a, "INPUT_ACK");
    advance_until(&mut b, "INPUT_ACK");
    assert_eq!(a.summary(), b.summary());
}

#[test]
fn bootstrap_disconnects_and_exact_resume_fences() {
    let scratch = Scratch::new("pfence");
    let mux = Mux::tm(&scratch, "m");
    let pane = fixture(&mux);
    let mut keeper = open(&mux, pane, 1, None);
    let cursor = drain_snapshot(&mut keeper);
    assert_eq!(frame(&mut open(&mux, pane, 2, None)), [1, 6]);
    assert_eq!(frame(&mut open(&mux, pane + 999, 1, None)), [1, 5]);
    for phase in 0..=3 {
        let deadline = Instant::now() + WAIT;
        loop {
            let mut peer = open(&mux, pane, 1, None);
            if phase > 0 {
                let begin = frame(&mut peer);
                if begin == [1, 1] {
                    assert!(Instant::now() < deadline, "checkpoint lease leaked");
                    continue;
                }
                assert_eq!(begin[0], 2);
                if phase > 1 {
                    assert_eq!(frame(&mut peer)[0], 3);
                }
                if phase > 2 {
                    while frame(&mut peer)[0] == 3 {}
                }
            }
            break;
        }
    }
    mux.ok(&["send-keys", "-t", "S", "input", "Enter"]);
    assert!(mux.capture_until("S", "INPUT_ACK", WAIT).contains("INPUT_ACK"));
    let mut resumed = open(&mux, pane, 1, Some(&cursor));
    assert_eq!(frame(&mut resumed), [&[5], cursor.as_slice()].concat());
    assert_eq!(frame(&mut resumed), frame(&mut keeper));
    let mut bad = cursor.clone();
    bad[36] ^= 1;
    assert_eq!(frame(&mut open(&mux, pane, 1, Some(&bad))), [1, 4]);
    mux.ok(&["respawn-pane", "-k", "-t", "S", "--", "sleep", "30"]);
    assert_eq!(frame(&mut open(&mux, pane, 1, Some(&cursor))), [1, 4]);
}

#[test]
fn nonreader_is_evicted_without_stalling_the_producing_pane() {
    let scratch = Scratch::new("pslow");
    let mux = Mux::tm(&scratch, "m");
    let pane = fixture(&mux);
    mux.ok(&[
        "new-session", "-d", "-s", "OTHER", "--", "sh", "-c",
        "printf 'READY\\n'; read -r input; printf 'OTHER_%s\\n' \"$input\"; exec sleep 30",
    ]);
    assert!(mux.capture_until("OTHER", "READY", WAIT).contains("READY"));
    let mut slow = open(&mux, pane, 1, None);
    let cursor = drain_snapshot(&mut slow);
    let mut keeper = open(&mux, pane, 1, Some(&cursor));
    assert_eq!(frame(&mut keeper), [&[5], cursor.as_slice()].concat());
    let (read_tail, tail_read) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let marker = b"STREAM_FLOOD_DONE";
        let mut matched = 0;
        loop {
            let message = frame(&mut keeper);
            assert_eq!(message[0], 6);
            if message[41] == 1 && message[42..].iter().any(|&byte| {
                matched = if byte == marker[matched] { matched + 1 } else { usize::from(byte == marker[0]) };
                matched == marker.len()
            }) {
                break;
            }
        }
        read_tail.send(()).unwrap();
        while frame(&mut keeper)[0] == 6 {}
    });
    mux.ok(&["send-keys", "-t", "S", "stream-flood", "Enter"]);
    mux.ok(&["send-keys", "-t", "OTHER", "PROGRESS", "Enter"]);
    assert!(mux.capture_until("OTHER", "OTHER_PROGRESS", WAIT).contains("OTHER_PROGRESS"));
    assert!(mux.capture_until("S", "STREAM_FLOOD_DONE", WAIT).contains("STREAM_FLOOD_DONE"));
    tail_read.recv_timeout(WAIT).unwrap();
    let message = frame(&mut open(&mux, pane, 1, Some(&cursor)));
    assert_eq!(message, [&[7], &cursor[20..], &[2]].concat(), "expected explicit lag termination");
    let mut received = 0;
    let mut buf = [0; 16384];
    loop {
        let read = slow.read(&mut buf).unwrap();
        if read == 0 {
            break;
        }
        received += read;
        assert!(received < 1024 * 1024, "nonreader received an unbounded backlog");
    }
    let fresh = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    assert!(fresh.summary().contains("STREAM_FLOOD_DONE"));
    mux.ok(&["kill-server"]);
    reader.join().unwrap();
}

#[test]
fn shared_terminal_controls_preserve_replica_continuation() {
    let scratch = Scratch::new("pcontrol");
    let mux = Mux::tm(&scratch, "m");
    let pane = fixture(&mux);
    mux.ok(&["send-keys", "-t", "S", "scroll", "Enter"]);
    assert!(mux.capture_until("S", "SCROLL_23", WAIT).contains("SCROLL_23"));
    let scenario = Scenario::new("shared terminal controls with pane observer").unwrap()
        .command(CommandSpec::new(mux.binary()).args(["-S", mux.socket().to_str().unwrap(), "attach", "-t", "S"]))
        .size(Size::new(40, 6).unwrap())
        .environment(TestEnv::hermetic().unwrap())
        .protocol_profile(ProtocolProfile::xterm_minimal_v1());
    let mut tui = PtyTest::spawn(scenario).unwrap();
    tui.wait_for_screen(tui.deadline(WAIT), "attached", |screen| screen.contains("SCROLL_23")).unwrap();
    let mut observer = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    observer.scroll_to(usize::MAX);
    assert!(observer.summary().contains("VT_FIXTURE_READY"));
    observer.scroll_to(0);

    mux.ok(&["clear-history", "-t", "S"]);
    assert!(observer.advance().unwrap());
    observer.scroll_to(usize::MAX);
    assert!(!observer.summary().contains("VT_FIXTURE_READY"));
    observer.scroll_to(0);
    assert_eq!(observer.summary(), mux.body(&["capture-pane", "-pt", "S"]));

    mux.ok(&["set-option", "-g", "history-limit", "100"]);
    assert!(observer.advance().unwrap());
    assert_eq!(observer.history_policy(), Some(100));
    tui.resize(Size::new(32, 8).unwrap()).unwrap();
    assert!(observer.advance().unwrap());
    assert_eq!(mux.body(&["display-message", "-p", "-t", "S", "#{pane_width}x#{pane_height}"]), "32x7");
    mux.ok(&["send-keys", "-R", "-t", "S", "input", "Enter"]);
    advance_until(&mut observer, "INPUT_ACK");
    assert_eq!(observer.summary(), mux.body(&["capture-pane", "-pt", "S"]));

    mux.ok(&["respawn-pane", "-k", "-t", "S", "--", env!("CARGO_BIN_EXE_tm-pty-fixture")]);
    assert!(mux.capture_until("S", "VT_FIXTURE_READY", WAIT).contains("VT_FIXTURE_READY"));
    assert!(observer.reconnect(mux.socket(), WAIT).is_err());
    let mut replacement = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    mux.ok(&["send-keys", "-t", "S", "input", "Enter"]);
    advance_until(&mut replacement, "INPUT_ACK");
    assert_eq!(replacement.summary(), mux.body(&["capture-pane", "-pt", "S"]));
}

#[test]
fn stream_admission_is_bounded_and_reclaimed_on_disconnect() {
    let scratch = Scratch::new("plimit");
    let mux = Mux::tm(&scratch, "m");
    let pane = fixture(&mux);
    #[cfg(target_os = "linux")]
    let (usage, baseline) = {
        let pid = mux.body(&["display-message", "-p", "-t", "S", "#{pid}"]);
        let usage = move || {
            let entries = |name| std::fs::read_dir(format!("/proc/{pid}/{name}")).unwrap().count();
            (entries("fd"), entries("task"))
        };
        let baseline = usage();
        (usage, baseline)
    };
    let mut first = open(&mux, pane, 1, None);
    let cursor = drain_snapshot(&mut first);
    let mut observers = vec![first];
    for _ in 1..32 {
        let mut peer = open(&mux, pane, 1, Some(&cursor));
        assert_eq!(frame(&mut peer)[0], 5);
        observers.push(peer);
    }
    assert_eq!(frame(&mut open(&mux, pane, 1, Some(&cursor))), [1, 2]);
    observers.pop();
    let deadline = Instant::now() + WAIT;
    loop {
        let reply = frame(&mut open(&mux, pane, 1, Some(&cursor)));
        if reply[0] == 5 {
            break;
        }
        assert_eq!(reply, [1, 2]);
        assert!(Instant::now() < deadline, "disconnect did not release observation slot");
    }
    drop(observers);
    #[cfg(target_os = "linux")]
    {
        let deadline = Instant::now() + WAIT;
        loop {
            let current = usage();
            if current.0 <= baseline.0 && current.1 <= baseline.1 {
                break;
            }
            assert!(Instant::now() < deadline, "resources did not return to {baseline:?}: {current:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn ordinary_large_history_bootstraps_but_oversized_pane_is_refused() {
    let scratch = Scratch::new("pbig");
    let mux = Mux::tm(&scratch, "m");
    mux.ok(&[
        "new-session", "-d", "-s", "S", "-x", "80", "-y", "40",
        "--", "sh", "-c",
        "i=0; while [ \"$i\" -lt 10040 ]; do printf 'LINE_%050d\\n' \"$i\"; i=$((i+1)); done; printf 'HISTORY_READY\\n'; sleep 30",
    ]);
    assert!(mux.capture_until("S", "HISTORY_READY", WAIT).contains("HISTORY_READY"));
    let pane: u64 = mux.body(&["display-message", "-p", "-t", "S", "#{pane_id}"])
        .strip_prefix('%').unwrap().parse().unwrap();
    let mut observer = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    assert!(observer.summary().contains("HISTORY_READY"));
    observer.scroll_to(10_000);
    let history = observer.summary();
    assert!(history.contains(&format!("LINE_{:050}", 10)), "{history}");
    drop(observer);
    mux.ok(&["new-session", "-d", "-s", "BIG", "-x", "4000", "-y", "800", "--", "sleep", "30"]);
    let pane = mux.body(&["display-message", "-p", "-t", "BIG", "#{pane_id}"])
        .strip_prefix('%').unwrap().parse().unwrap();
    let mut oversized = open(&mux, pane, 1, None);
    let message = frame(&mut oversized);
    assert_eq!((message[0], message[33]), (7, 1));
    assert_eq!(mux.body(&["display-message", "-p", "-t", "BIG", "#{window_width}x#{window_height}"]), "4000x800");
}

#[test]
fn resize_over_replica_budget_preserves_the_last_applied_grid() {
    let scratch = Scratch::new("pbudget");
    let mux = Mux::tm(&scratch, "m");
    let pane = fixture(&mux);
    let scenario = Scenario::new("resize observed pane").unwrap()
        .command(CommandSpec::new(mux.binary()).args(["-S", mux.socket().to_str().unwrap(), "attach", "-t", "S"]))
        .size(Size::new(40, 6).unwrap())
        .environment(TestEnv::hermetic().unwrap())
        .protocol_profile(ProtocolProfile::xterm_minimal_v1());
    let mut tui = PtyTest::spawn(scenario).unwrap();
    tui.wait_for_screen(tui.deadline(WAIT), "attached", |screen| screen.contains("VT_FIXTURE_READY")).unwrap();
    let path = scratch.root().join("proxy");
    let listener = UnixListener::bind(&path).unwrap();
    let daemon = mux.socket().to_path_buf();
    let proxy = std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        let mut daemon = UnixStream::connect(daemon).unwrap();
        client.set_read_timeout(Some(WAIT)).unwrap();
        daemon.set_read_timeout(Some(WAIT)).unwrap();
        let mut version = [0; 4];
        client.read_exact(&mut version).unwrap();
        daemon.write_all(&version).unwrap();
        daemon.read_exact(&mut version).unwrap();
        client.write_all(&version).unwrap();
        relay_frame(&mut client, &mut daemon);
        let (mut response, mut output) = (daemon.try_clone().unwrap(), client.try_clone().unwrap());
        std::thread::scope(|scope| {
            let reply = scope.spawn(|| std::io::copy(&mut response, &mut output).unwrap());
            let termination = relay_frame(&mut client, &mut daemon);
            daemon.shutdown(std::net::Shutdown::Write).unwrap();
            reply.join().unwrap();
            termination
        })
    });
    let mut observer = Observer::connect(&path, pane, WAIT).unwrap();
    assert_eq!(observer.history_policy(), Some(10_000));
    tui.resize(Size::new(120, 50).unwrap()).unwrap();
    while observer.history_policy() == Some(10_000) {
        assert!(observer.advance().unwrap());
    }
    let history_limit = observer.history_policy().unwrap();
    assert!((1..10_000).contains(&history_limit));
    let summary = observer.summary();
    tui.resize(Size::new(4000, 800).unwrap()).unwrap();
    let error = observer.advance().unwrap_err();
    assert_eq!(error.get_ref().and_then(|error| error.downcast_ref()), Some(&Termination::Budget));
    assert_eq!(observer.summary(), summary);
    assert_eq!(observer.history_policy(), Some(history_limit));
    assert!(!observer.advance().unwrap());
    let termination = proxy.join().unwrap();
    assert_eq!(termination.len(), 34);
    assert_eq!((termination[0], termination[33]), (7, 1));
}

#[test]
fn observer_stays_connected_through_short_line_burst_with_full_history() {
    let scratch = Scratch::new("pburst");
    let mux = Mux::tm(&scratch, "m");
    mux.ok(&[
        "new-session", "-d", "-s", "S", "-x", "80", "-y", "24", "--", "sh", "-c",
        "awk 'BEGIN {for (i=0; i<10024; i++) print \"x\"}'; printf 'HISTORY_READY\\n'; read -r input; awk 'BEGIN {for (i=0; i<1200; i++) print \"x\"}'; printf 'BURST_DONE\\n'; read -r input",
    ]);
    assert!(mux.capture_until("S", "HISTORY_READY", WAIT).contains("HISTORY_READY"));
    let pane = mux.body(&["display-message", "-p", "-t", "S", "#{pane_id}"])
        .strip_prefix('%').unwrap().parse().unwrap();
    let mut observer = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    mux.ok(&["send-keys", "-t", "S", "go", "Enter"]);
    advance_until(&mut observer, "BURST_DONE");
    mux.ok(&["send-keys", "-t", "S", "done", "Enter"]);
    while observer.advance().unwrap() {}
}

#[test]
fn killed_pane_and_server_shutdown_have_distinct_reasons() {
    let scratch = Scratch::new("pstop");
    let mux = Mux::tm(&scratch, "m");
    let pane = fixture(&mux);
    mux.ok(&["new-session", "-d", "-s", "KEEP", "--", "sleep", "30"]);
    let kept = mux.body(&["display-message", "-p", "-t", "KEEP", "#{pane_id}"])
        .strip_prefix('%').unwrap().parse().unwrap();
    let mut victim = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    let mut survivor = Observer::connect(mux.socket(), kept, WAIT).unwrap();
    mux.ok(&["kill-pane", "-t", "S"]);
    let gone = victim.advance().unwrap_err();
    assert_eq!(gone.get_ref().and_then(|error| error.downcast_ref()), Some(&Termination::PaneGone { drained: false }));
    mux.ok(&["kill-server"]);
    let shutdown = survivor.advance().unwrap_err();
    assert_eq!(shutdown.get_ref().and_then(|error| error.downcast_ref()), Some(&Termination::ServerShutdown));
}

#[test]
fn display_output_does_not_consume_replica_capacity() {
    let scratch = Scratch::new("poutput");
    let mux = Mux::tm(&scratch, "m");
    mux.ok(&[
        "new-session", "-d", "-s", "S", "-x", "80", "-y", "24", "--", "sh", "-c",
        concat!(
            "printf 'READY\\n'; read -r input; ",
            "awk 'BEGIN {for (i=0;i<4096;i++) printf \"\\033[31mX\\033[0m\"}'; printf '\\r\\nSGR_DONE\\n'; read -r input; ",
            "awk 'BEGIN {for (i=0;i<8192;i++) printf \"\\t\"}'; printf '\\r\\nTAB_DONE\\n'; read -r input; ",
            "printf '\\033[?7l\\033[24;80H'; awk 'BEGIN {for (i=0;i<4096;i++) printf \"\\b界\"}'; ",
            "printf '\\033[?7h\\r\\nWIDE_DONE\\n'; read -r input",
        ),
    ]);
    assert!(mux.capture_until("S", "READY", WAIT).contains("READY"));
    let pane = mux.body(&["display-message", "-p", "-t", "S", "#{pane_id}"])
        .strip_prefix('%').unwrap().parse().unwrap();
    let mut observer = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    for marker in ["SGR_DONE", "TAB_DONE", "WIDE_DONE"] {
        mux.ok(&["send-keys", "-t", "S", "go", "Enter"]);
        advance_until(&mut observer, marker);
    }
}

#[test]
fn history_policy_increase_reclamps_and_keeps_the_observer_connected() {
    let scratch = Scratch::new("phlimit");
    let mux = Mux::tm(&scratch, "m");
    let pane = fixture(&mux);
    let mut observer = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    mux.ok(&["set-option", "-g", "history-limit", "100"]);
    assert!(observer.advance().unwrap());
    assert_eq!(observer.history_policy(), Some(100));
    let summary = observer.summary();
    mux.ok(&["set-option", "-g", "history-limit", "1000000"]);
    assert!(observer.advance().unwrap());
    assert_eq!(observer.summary(), summary);
    assert!((10_000..1_000_000).contains(&observer.history_policy().unwrap()));
    let fresh = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    assert_eq!(fresh.history_policy(), observer.history_policy());
    mux.ok(&["send-keys", "-t", "S", "scroll", "Enter"]);
    advance_until(&mut observer, "SCROLL_23");
}

#[test]
fn wide_panes_bootstrap_with_the_announced_newest_history() {
    let scratch = Scratch::new("pclamp");
    let mux = Mux::tm(&scratch, "m");
    for (cols, rows) in [(120, 50), (300, 100)] {
        let session = format!("w{cols}");
        mux.ok(&[
            "new-session", "-d", "-s", &session, "-x", &cols.to_string(), "-y", &rows.to_string(),
            "--", "sh", "-c",
            "awk 'BEGIN {for (i=0; i<10100; i++) printf \"LINE_%05d\\n\", i}'; printf 'READY\\n'; read -r input",
        ]);
        assert!(mux.capture_until(&session, "READY", WAIT).contains("READY"));
        let pane = mux.body(&["display-message", "-p", "-t", &session, "#{pane_id}"])
            .strip_prefix('%').unwrap().parse().unwrap();
        let mut observer = Observer::connect(mux.socket(), pane, WAIT).unwrap();
        let limit = observer.history_policy().unwrap();
        assert!((1..10_000).contains(&limit));
        assert!(observer.summary().contains("READY"));
        observer.scroll_to(usize::MAX);
        let history = observer.summary();
        let first = 10_102 - rows - limit;
        assert_eq!(history.lines().next(), Some(format!("LINE_{first:05}").as_str()));
        let canonical = mux.body(&["capture-pane", "-p", "-S", "-", "-t", &session]);
        assert!(canonical.contains(&format!("LINE_{:05}", first - 1)));
    }
}

#[test]
fn normal_last_pane_exit_delivers_final_output_and_drained_end() {
    let scratch = Scratch::new("pdrain");
    let mux = Mux::tm(&scratch, "m");
    mux.ok(&[
        "new-session", "-d", "-s", "S", "--", "sh", "-c",
        "printf 'READY\\n'; read -r input; printf 'DRAINED_TAIL\\n'",
    ]);
    assert!(mux.capture_until("S", "READY", WAIT).contains("READY"));
    let pane = mux.body(&["display-message", "-p", "-t", "S", "#{pane_id}"])
        .strip_prefix('%').unwrap().parse().unwrap();
    let mut observer = Observer::connect(mux.socket(), pane, WAIT).unwrap();
    mux.ok(&["send-keys", "-t", "S", "go", "Enter"]);
    advance_until(&mut observer, "DRAINED_TAIL");
    while observer.advance().unwrap() {}
}
