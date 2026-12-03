from contextlib import contextmanager
import os
import signal
import sys


class Interrupted(BaseException):
    pass


@contextmanager
def stop_cleanly():
    signals = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGQUIT)
    previous = {}

    def stop(signum, _frame):
        for watched in signals:
            signal.signal(watched, signal.SIG_DFL)
        raise Interrupted(signum)

    try:
        for watched in signals:
            previous[watched] = signal.signal(watched, stop)
        try:
            yield
        except Interrupted as interrupted:
            signum, = interrupted.args
            print("qualification interrupted; completed JSONL rows are retained", file=sys.stderr)
            os.kill(os.getpid(), signum)
    finally:
        for watched, handler in previous.items():
            signal.signal(watched, handler)
