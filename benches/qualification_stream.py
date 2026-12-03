"""Paired detached-output runs with and without the reference observation client."""

import argparse
import json
import os
from pathlib import Path
import select
import shlex
import socket
import subprocess
import sys
import tempfile
import threading
import time

from qualification_signals import stop_cleanly


def proc(pid):
    stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    status = Path(f"/proc/{pid}/status").read_text().splitlines()
    sizes = [int(row.split()[1]) for name in ("VmHWM", "VmRSS")
             for row in status if row.startswith(f"{name}:")]
    return [int(stat[11]) + int(stat[12]), *sizes]


def relay(listener, daemon_path, counts, header, stop):
    with listener.accept()[0] as client, socket.socket(socket.AF_UNIX) as daemon:
        daemon.connect(str(daemon_path))
        peers = [client, daemon]
        for peer in peers:
            peer.settimeout(8)
        while not stop.is_set():
            for peer in select.select(peers, [], [], 0.05)[0]:
                data = peer.recv(65536)
                if not data:
                    return
                direction = peers.index(peer)
                if direction == 1 and len(header) < 69:
                    header.extend(data[:69 - len(header)])
                counts[direction] += len(data)
                peers[1 - direction].sendall(data)


def resume_wire(path, pane, header):
    assert len(header) == 69 and header[4:9] == b"\x3d\0\0\0\x02"
    cursor = bytes(header[9:61])
    request = b"\x39" + pane.to_bytes(8, "little") + b"\x01\0\0\0\x01" + cursor + b"\0"
    with socket.socket(socket.AF_UNIX) as peer:
        peer.settimeout(8)
        started = time.perf_counter_ns()
        peer.connect(str(path))
        with peer.makefile("rb") as source:
            def frame():
                prefix = source.read(4)
                assert len(prefix) == 4
                length = int.from_bytes(prefix, "little")
                assert 0 < length <= 16500
                payload = source.read(length)
                assert len(payload) == length
                return payload

            peer.sendall(header[:4])
            assert source.read(4) == header[:4]
            peer.sendall(len(request).to_bytes(4, "little") + request)
            reply = frame()
            assert reply == b"\x05" + cursor
            accepted = (time.perf_counter_ns() - started) / 1e6
            pending = b""
            while True:
                event = frame()
                assert event[0] == 6
                if event[41] == 1:
                    pending += event[42:]
                    if b"FINISHED" in pending:
                        return accepted, (time.perf_counter_ns() - started) / 1e6
                    pending = pending[-7:]


def wait_marker(pipe, marker):
    pending = b""
    end = time.monotonic() + 8
    while select.select([pipe], [], [], max(0, end - time.monotonic()))[0]:
        data = os.read(pipe.fileno(), 65536)
        if not data:
            break
        pending += data
        if marker in pending:
            return
        pending = pending[-len(marker):]
        if time.monotonic() >= end:
            break
    raise RuntimeError(f"observer did not reach {marker!r}")


def run(binary, example, env, rows, paired_index, rate=None, resume_client=None):
    with tempfile.TemporaryDirectory(prefix="t7-", dir=env["TMPDIR"]) as tmp:
        daemon_path = Path(tmp) / "s"

        def command(*args):
            return subprocess.run([binary, "-S", daemon_path, *args], env=env,
                                  check=True, capture_output=True, timeout=8).stdout

        def capture_until(marker):
            end = time.monotonic() + 8
            while time.monotonic() < end:
                contents = command("capture-pane", "-pt", "S")
                if marker in contents:
                    return contents
                time.sleep(0.005)
            raise RuntimeError(f"capture did not reach {marker!r}")

        child = None
        worker = None
        listener = None
        stop = threading.Event()
        counts = [0, 0]
        header = bytearray()
        relay_failure = []
        bootstrap = None
        boot_bytes = 0
        try:
            produce = f"seq -f 'O%06.0f' {rows}"
            if rate is not None:
                pacing = """
import os, sys, time
rows, rate = map(int, sys.argv[1:])
batch = max(1, rate // 100)
started = time.monotonic()
for first in range(1, rows + 1, batch):
    end = min(rows + 1, first + batch)
    time.sleep(max(0, (end - 1) / rate - (time.monotonic() - started)))
    data = b"".join(f"O{i:06}\\n".encode() for i in range(first, end))
    while data:
        data = data[os.write(1, data):]
"""
                produce = shlex.join([sys.executable, "-c", pacing, str(rows), str(rate)])
            program = (f"stty -echo; seq -f 'H%05.0f' 10006; echo READY; read -r go; "
                       f"{produce} && echo FINISHED; exec sleep 30")
            command("new-session", "-d", "-s", "S", "-x", "40", "-y", "8", "--", "sh", "-c", program)
            capture_until(b"READY")
            assert command("capture-pane", "-pS", "-", "-t", "S").splitlines()[0] == b"H00001"
            pid = int(command("display-message", "-p", "-t", "S", "#{pid}"))
            start_cpu = proc(pid)[0]
            if example:
                pane = command("display-message", "-p", "-t", "S", "#{pane_id}").strip().decode()
                listener = socket.socket(socket.AF_UNIX)
                proxy = Path(tmp) / "p"
                listener.bind(str(proxy))
                listener.listen()
                listener.settimeout(8)

                def forward():
                    try:
                        relay(listener, daemon_path, counts, header, stop)
                    except OSError as exc:
                        if not stop.is_set():
                            relay_failure.append(exc)

                worker = threading.Thread(target=forward)
                worker.start()
                started = time.perf_counter_ns()
                client = [resume_client, proxy, daemon_path, pane] if resume_client else [example, proxy, pane]
                child = subprocess.Popen(client, env=env, stdin=subprocess.PIPE,
                                         stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                wait_marker(child.stdout, b"READY")
                bootstrap = (time.perf_counter_ns() - started) / 1e6
                boot_bytes = counts[1]

            started = time.perf_counter_ns()
            command("send-keys", "-t", "S", "go", "Enter")
            control_start = time.perf_counter_ns()
            assert command("display-message", "-p", "-t", "S", "CONTROL").strip() == b"CONTROL"
            control = (time.perf_counter_ns() - control_start) / 1e6
            loss = None
            if child and not resume_client:
                try:
                    wait_marker(child.stdout, b"FINISHED")
                except RuntimeError:
                    child.wait(timeout=2)
                    error = child.stderr.read().decode()
                    if child.returncode != 1 or "error: Lagged" not in error:
                        raise RuntimeError(f"unexpected observer failure: {error}")
                    loss = "Lagged"
            captured = capture_until(b"FINISHED")
            assert f"O{rows:06}".encode() in captured
            completed = (time.perf_counter_ns() - started) / 1e6
            daemon = proc(pid)
            daemon[0] -= start_cpu
            report = dict(pair=paired_index, rows=rows, observer=bool(child), completed_ms=completed,
                          control_ms=control, bootstrap_ms=bootstrap, bootstrap_bytes=boot_bytes,
                          live_bytes=counts[1] - boot_bytes, request_bytes=counts[0],
                          daemon=daemon, replica=proc(child.pid) if child and not loss else None,
                          loss=loss, resume_ms=None, target_rows_per_s=rate)
            if relay_failure:
                raise relay_failure[0]
            if child and resume_client:
                stdout, stderr = child.communicate(input=f"O{rows:06}\n".encode(), timeout=8)
                if child.returncode != 0:
                    raise RuntimeError(f"resume client failed: {stderr.decode()}")
                samples, summary = stdout.decode().split("\n", 1)
                fence, applied, records = map(int, samples.split())
                assert summary.strip() == captured.decode().strip()
                report["replica_resume"] = dict(fence_ms=fence / 1e6, applied_ms=applied / 1e6,
                                                records=records)
            elif child and not loss and rows == 100 and rate is None:
                report["resume_ms"] = resume_wire(daemon_path, int(pane.removeprefix("%")), header)
            print(json.dumps(report), flush=True)
        finally:
            stop.set()
            if child:
                child.terminate()
                child.wait(timeout=8)
                child.stdin.close()
                child.stdout.close()
                child.stderr.close()
            if worker:
                worker.join(timeout=9)
            if listener:
                listener.close()
            if daemon_path.exists():
                command("kill-server")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tm")
    parser.add_argument("observe_pane")
    parser.add_argument("--pairs", type=int, default=5)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--rates", nargs="+", type=int, help="pace 100,000 rows at each listed rows/sec")
    mode.add_argument("--resume-client", help="run the optimized qualification_resume example")
    args = parser.parse_args()
    env = {key: value for key, value in os.environ.items()
           if key not in ("TMUX", "TMUX_PANE", "TM_SOCKET", "TM_CONFIG")}
    scratch = Path(__file__).resolve().parents[1] / ".work/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    env.update(TERM="xterm-256color", TMPDIR=str(scratch), TMUX_TMPDIR=str(scratch))
    with stop_cleanly():
        for index in range(args.pairs):
            if args.resume_client:
                for rows in (100, 10000):
                    run(args.tm, args.observe_pane, env, rows, index, resume_client=args.resume_client)
            else:
                workloads = [(100000, rate) for rate in args.rates] if args.rates else [(100, None), (100000, None)]
                for rows, rate in workloads:
                    for example in (None, args.observe_pane)[::(-1 if index % 2 else 1)]:
                        run(args.tm, example, env, rows, index, rate=rate)
