"""Linux paired PTY qualification: BASE CANDIDATE PAIRS [extended|memory|memory16|copy-output]."""

import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shlex
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

from qualification_signals import stop_cleanly

root = Path(__file__).resolve().parents[1]
env = os.environ.copy()
for key in ("TMUX", "TMUX_PANE", "TM_SOCKET", "TM_CONFIG"):
    env.pop(key, None)
env.update(TERM="xterm-256color", TMPDIR=str(root / ".work/tmp"), TMUX_TMPDIR=str(root / ".work/tmp"))
controlled = sys.argv[4:] == ["memory16"]
measure_memory = controlled or sys.argv[4:] == ["memory"]


def run(binary, workload, run_id, pane_count=None, client_count=1):
    with tempfile.TemporaryDirectory(prefix="t7-", dir=env["TMPDIR"]) as scratch:
        socket = Path(scratch) / "s"

        def command(*args):
            result = subprocess.run(
                [binary, "-S", str(socket), *args],
                env=env, capture_output=True, timeout=5, text=True,
            )
            if result.returncode != 0:
                raise RuntimeError(f"{args!r}: {result.stderr}")
            return result.stdout

        child = None
        master = slave = None
        followers = []
        stop_samples = threading.Event()
        sampler = None
        samples = []
        sampling_errors = []
        try:
            start_output = Path(scratch) / "go"
            finished_output = Path(scratch) / "done"
            if workload == "copy-output":
                os.mkfifo(start_output)
            programs = {
                "typing": r"""stty -echo; echo READY; while IFS= read -r line; do printf '\033[H\033[2KVISIBLE_%s\n' "$line"; done""",
                "copy": r"""stty -echo; echo READY; read -r line; seq -f 'ROW%05.0f' 10000; echo HISTORY_END; sleep 60""",
                "copy-output": ("stty -echo; echo READY; read -r line; "
                                "seq -f 'ROW%05.0f' 10000; echo HISTORY_END; "
                                f"read -r line < {shlex.quote(str(start_output))}; "
                                "seq -f 'NOISY%06.0f' 100000; echo NOISE_END; "
                                f"touch {shlex.quote(str(finished_output))}; sleep 60"),
                "noisy": r"""stty -echo; echo READY; read -r line; seq -f 'NOISY%06.0f' 100000; echo NOISE_END; sleep 60""",
                "redraw": r"""stty -echo; echo READY; while IFS= read -r line; do printf '\033[2J'; for r in $(seq 1 38); do printf '\033[%s;1H%070d' "$r" "$r"; done; printf '\033[1;1HREDRAW_%s' "$line"; done""",
                "reconnect": r"""stty -echo; echo READY; while IFS= read -r line; do printf '\033[H\033[2KVISIBLE_%s\n' "$line"; done""",
            }
            primary = "printf 'READY\\n'; exec sleep 60" if workload == "copy-output" else programs[workload]
            command("new-session", "-d", "-s", "S", "-x", "120", "-y", "40", "--", "sh", "-c", primary)
            command("set-option", "-g", "history-limit", "10000")
            if workload == "copy-output":
                command("new-session", "-d", "-s", "SOURCE", "-x", "120", "-y", "39", "--", "sh", "-c",
                        programs[workload])

            def capture_marker(target, marker):
                until = time.monotonic() + 8
                while marker not in command("capture-pane", "-pt", target):
                    if time.monotonic() >= until:
                        raise RuntimeError(f"{target} did not capture {marker!r}")
                    time.sleep(0.005)

            if pane_count is None:
                pane_count = 1 if workload in ("copy", "copy-output", "redraw", "reconnect") else 4
            if pane_count > 1:
                pane = command("display-message", "-p", "-t", "S", "#{pane_id}").strip()
                to_split = [(pane, True)]
                ready = []
                for index in range(1, pane_count):
                    target, horizontal = to_split.pop(0)
                    marker = f"F{index:02}"
                    program = ["sh", "-c", f"printf '{marker}'; exec sleep 60"] if controlled else ["sleep", "60"]
                    new_pane = command("split-window", "-dh" if horizontal else "-dv", "-P",
                                       "-F", "#{pane_id}", "-t", target, "--", *program).strip()
                    ready.append((new_pane, marker))
                    to_split.extend(((target, not horizontal), (new_pane, not horizontal)))
                if controlled:
                    for target, marker in ready:
                        until = time.monotonic() + 5
                        while marker not in command("capture-pane", "-p", "-t", target):
                            if time.monotonic() >= until:
                                raise RuntimeError(f"pane {target} never rendered {marker}")
                            time.sleep(0.005)
            daemon = int(command("display-message", "-p", "-t", "S", "#{pid}"))
            master, slave = pty.openpty()
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
            child = subprocess.Popen(
                [binary, "-S", str(socket), "attach-session", "-t", "S"],
                env=env, stdin=slave, stdout=slave, stderr=slave, start_new_session=True,
            )
            os.close(slave)
            slave = None

            wire = 0

            def wait_for(marker):
                nonlocal wire
                if controlled:
                    pending = {fd: b"" for fd in [master, *[fd for _, fd in followers]]}
                    until = time.monotonic() + 8
                    while pending:
                        readable, _, _ = select.select(list(pending), [], [], max(0, until - time.monotonic()))
                        if not readable:
                            raise RuntimeError(f"{len(pending)} clients did not render {marker!r}")
                        for fd in readable:
                            part = os.read(fd, 65536)
                            wire += len(part)
                            data = pending[fd] + part
                            if marker in data:
                                del pending[fd]
                            else:
                                pending[fd] = data[-len(marker):]
                    return
                pending = b""
                until = time.monotonic() + 8
                while time.monotonic() < until:
                    readable, _, _ = select.select([master, *[fd for _, fd in followers]], [], [], until - time.monotonic())
                    if not readable:
                        break
                    for _, fd in followers:
                        if fd in readable:
                            wire += len(os.read(fd, 65536))
                    if master not in readable:
                        continue
                    try:
                        part = os.read(master, 65536)
                    except OSError as error:
                        if error.errno != errno.EIO:
                            raise
                        raise RuntimeError(f"attach client exited before {marker!r}") from error
                    wire += len(part)
                    pending += part
                    if marker in pending:
                        return
                    pending = pending[-len(marker):]
                raise RuntimeError(f"wait for {marker!r} timed out")

            wait_for(b"READY")
            for _ in range(1, client_count):
                fd, extra_slave = pty.openpty()
                fcntl.ioctl(extra_slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
                follower = subprocess.Popen(
                    [binary, "-S", str(socket), "attach-session", "-t", "S"],
                    env=env, stdin=extra_slave, stdout=extra_slave, stderr=extra_slave, start_new_session=True,
                )
                os.close(extra_slave)
                followers.append((follower, fd))
                until = time.monotonic() + 8
                pending = b""
                while b"READY" not in pending:
                    if time.monotonic() >= until or not select.select([fd], [], [], until-time.monotonic())[0]:
                        raise RuntimeError("follower attach did not render READY")
                    pending += os.read(fd, 65536)
            before = wire
            timings = []
            control = None
            if measure_memory:
                pids = (daemon, child.pid, *(follower.pid for follower, _ in followers))

                def sample_memory():
                    try:
                        while not stop_samples.is_set():
                            start = time.monotonic_ns()
                            totals = dict(Rss=0, Pss=0, Private_Clean=0, Private_Dirty=0)
                            for pid in pids:
                                for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
                                    key, _, value = line.partition(":")
                                    if key in totals:
                                        totals[key] += int(value.split()[0])
                            samples.append((time.monotonic_ns() - start, totals))
                            stop_samples.wait(0.002)
                    except Exception as error:
                        sampling_errors.append(error)

                sampler = threading.Thread(target=sample_memory)
                sampler.start()
            if workload in ("typing", "redraw"):
                for index in range(20):
                    token = f"Q{index:03}".encode()
                    started = time.perf_counter_ns()
                    os.write(master, token + b"\r")
                    wait_for((b"VISIBLE_" if workload == "typing" else b"REDRAW_") + token)
                    timings.append((time.perf_counter_ns() - started) / 1e6)
            elif workload in ("copy", "copy-output"):
                if workload == "copy-output":
                    capture_marker("SOURCE", "READY")
                    command("send-keys", "-t", "SOURCE", "go", "Enter")
                    capture_marker("SOURCE", "HISTORY_END")
                else:
                    os.write(master, b"go\r")
                    wait_for(b"HISTORY_END")
                started = time.perf_counter_ns()
                if workload == "copy-output":
                    command("copy-mode", "-s", "SOURCE", "-t", "S")
                else:
                    os.write(master, b"\x01[")
                wait_for(b"[0/")
                if workload == "copy-output":
                    until = time.monotonic() + 8
                    while True:
                        try:
                            fd = os.open(start_output, os.O_WRONLY | os.O_NONBLOCK)
                            break
                        except OSError as error:
                            if error.errno != errno.ENXIO or time.monotonic() >= until:
                                raise
                            time.sleep(0.005)
                    with os.fdopen(fd, "w") as producer:
                        producer.write("go\n")
                command("send-keys", "-X", "-t", "S", "history-top")
                wait_for(b"ROW00001")
                timings.append((time.perf_counter_ns() - started) / 1e6)
                if workload == "copy-output":
                    until = time.monotonic() + 8
                    while not finished_output.exists():
                        if time.monotonic() >= until:
                            raise RuntimeError("output did not progress while copy mode was frozen")
                        time.sleep(0.005)
                    capture_marker("SOURCE", "NOISE_END")
            elif workload == "noisy":
                started = time.perf_counter_ns()
                os.write(master, b"go\r")
                control_start = time.perf_counter_ns()
                assert command("display-message", "-p", "-t", "S", "CONTROL").strip() == "CONTROL"
                control = (time.perf_counter_ns() - control_start) / 1e6
                wait_for(b"NOISE_END")
                timings.append((time.perf_counter_ns() - started) / 1e6)
            else:
                child.terminate()
                child.wait(timeout=5)
                os.close(master)
                master = None
                started = time.perf_counter_ns()
                command("send-keys", "-t", "S", "DETACHED", "Enter")
                until = time.monotonic() + 8
                while "VISIBLE_DETACHED" not in command("capture-pane", "-pt", "S"):
                    if time.monotonic() >= until:
                        raise RuntimeError("detached marker timeout")
                detached = (time.perf_counter_ns() - started) / 1e6
                master, slave = pty.openpty()
                fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
                started = time.perf_counter_ns()
                child = subprocess.Popen(
                    [binary, "-S", str(socket), "attach-session", "-t", "S"],
                    env=env, stdin=slave, stdout=slave, stderr=slave, start_new_session=True,
                )
                os.close(slave)
                slave = None
                wait_for(b"VISIBLE_DETACHED")
                timings.append((time.perf_counter_ns() - started) / 1e6)
                control = detached

            def resource(pid):
                status = Path(f"/proc/{pid}/status").read_text()
                hwm = next(int(line.split()[1]) for line in status.splitlines() if line.startswith("VmHWM:"))
                rss = next(int(line.split()[1]) for line in status.splitlines() if line.startswith("VmRSS:"))
                stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
                return hwm, rss, int(stat[11]) + int(stat[12])

            server = resource(daemon)
            client_stats = [resource(child.pid), *[resource(follower.pid) for follower, _ in followers]]
            client = [sum(values) for values in zip(*client_stats)]
            peaks = {}
            if sampler is not None:
                stop_samples.set()
                sampler.join()
                if sampling_errors:
                    raise sampling_errors[0]
                peaks = {key: max(totals[key] for _, totals in samples) for key in ("Rss", "Pss")}
                peaks["Uss"] = max(totals["Private_Clean"] + totals["Private_Dirty"] for _, totals in samples)
                peaks["samples"] = len(samples)
                peaks["max_sweep_ms"] = max(duration for duration, _ in samples) / 1e6
                peaks["p95_sweep_ms"] = sorted(duration for duration, _ in samples)[int(len(samples) * .95)] / 1e6
                peaks["retained"] = samples[-1][1]
            print(json.dumps(dict(binary=binary, workload=workload, run=run_id, timings_ms=timings,
                                  panes=pane_count, clients=client_count, control_ms=control,
                                  wire=wire - before, server=server, client=client, peaks=peaks)), flush=True)
        finally:
            if sampler is not None:
                stop_samples.set()
                sampler.join()
            if child is not None:
                if child.poll() is None:
                    child.terminate()
                child.wait(timeout=5)
            for fd in (master, slave):
                if fd is not None:
                    os.close(fd)
            for follower, fd in followers:
                if follower.poll() is None:
                    follower.terminate()
                follower.wait(timeout=5)
                os.close(fd)
            if socket.exists():
                command("kill-server")


Path(env["TMPDIR"]).mkdir(parents=True, exist_ok=True)
extended = len(sys.argv) > 4 and sys.argv[4] == "extended"
with stop_cleanly():
    for run_id in range(int(sys.argv[3])):
        for binary in sys.argv[1:3][::(-1 if run_id % 2 else 1)]:
            if measure_memory:
                for panes in ((16,) if controlled else (4, 16)):
                    for clients in (1, 2, 4):
                        run(binary, "typing", run_id, panes, clients)
            elif extended:
                for panes in (1, 4, 16):
                    for clients in (1, 2, 4):
                        run(binary, "typing", run_id, panes, clients)
                for workload in ("redraw", "reconnect"):
                    run(binary, workload, run_id)
            elif sys.argv[4:] == ["copy-output"]:
                run(binary, "copy-output", run_id)
            else:
                for workload in ("typing", "copy", "noisy"):
                    run(binary, workload, run_id)
