use super::{SharedState, ShutdownGate};
use crate::pane_stream::{Admission, Event, Refusal, Termination};
use crate::protocol::observation::{self, Cursor, Message, Observe};
use crate::terminal::PaneTerminal;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const WRITE_TIMEOUT: Duration = Duration::from_millis(250);

pub(super) fn serve(mut stream: UnixStream, shared: &SharedState, gate: &ShutdownGate, request: Observe) {
    if stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err() {
        return;
    }
    let _ = deliver(&mut stream, shared, gate, request);
}

fn deliver(stream: &mut UnixStream, shared: &SharedState, gate: &ShutdownGate, request: Observe) -> io::Result<()> {
    let (mut wake_reader, wake_writer) = UnixStream::pair()?;
    wake_reader.set_nonblocking(true)?;
    wake_writer.set_nonblocking(true)?;
    let mut budget_cut = None;
    let admitted = (|| {
        if request.backend != observation::BACKEND {
            return Err(Refusal::UnsupportedBackend);
        }
        if gate.is_closing() {
            return Err(Refusal::Ended);
        }
        static INSTANCE: OnceLock<[u64; 2]> = OnceLock::new();
        let daemon = if let Some(id) = INSTANCE.get() {
            *id
        } else {
            let candidate = daemon_id().map_err(|_| Refusal::Limit)?;
            *INSTANCE.get_or_init(|| candidate)
        };
        let state = shared.lock().map_err(|_| Refusal::Ended)?;
        if let Some(cursor) = request.resume {
            if cursor.daemon != daemon || cursor.backend != request.backend {
                return Err(Refusal::ResyncRequired);
            }
            let pane = state.find_pane(request.pane).ok_or(Refusal::ResyncRequired)?;
            if pane.dead {
                return Err(Refusal::Ended);
            }
            if pane.pty.is_shared() || (pane.copy_mode.is_some() && pane.copy_source.is_none()) {
                return Err(Refusal::ResyncRequired);
            }
            let admission = state.observation.get_or_init(Admission::default);
            let subscription = pane.pty.with_stream(|stream| stream.resume(admission, cursor.cut))
                .ok_or(Refusal::Ended)??;
            Ok((subscription, None, cursor))
        } else {
            if let Some(pane) = state.find_pane(request.pane)
                && !pane.dead && !pane.pty.is_shared()
                && (pane.copy_mode.is_none() || pane.copy_source.is_some())
            {
                let (cols, rows, history) = pane.terminal.replica_geometry();
                if PaneTerminal::replica_capacity(cols, rows, history).is_none() {
                    budget_cut = pane.pty.with_stream(|sequencer| sequencer.cut());
                    return Err(Refusal::Budget);
                }
            }
            let (subscription, snapshot) = state.observe_snapshot(request.pane)?;
            let cursor = Cursor { daemon, backend: request.backend, cut: snapshot.cut() };
            Ok((subscription, Some(snapshot), cursor))
        }
    })();
    let (mut subscription, snapshot, cursor) = match admitted {
        Ok(state) => state,
        Err(Refusal::Lagged) if let Some(cursor) = request.resume => {
            return stop(stream, cursor.cut, Refusal::Lagged);
        }
        Err(Refusal::Budget) if let Some(cut) = budget_cut => return stop(stream, cut, Refusal::Budget),
        Err(error) => return observation::write(stream, Message::Error(error)),
    };
    let _wire = match subscription.reserve_wire() {
        Ok(wire) => wire,
        Err(error) => return stop(stream, cursor.cut, error),
    };
    subscription.set_wake(wake_writer);
    let delivered = cursor.cut;
    if let Some(snapshot) = snapshot {
        observation::write(stream, Message::SnapshotBegin(cursor))?;
        let mut index = 0;
        let mut failure = Ok(());
        let result = snapshot.encode(|bytes| {
            if gate.is_closing() {
                return false;
            }
            failure = observation::write(stream, Message::SnapshotChunk(index, bytes.to_vec()));
            index += 1;
            failure.is_ok()
        });
        failure?;
        if gate.is_closing() {
            return observation::write(stream, Message::Terminated(delivered, Termination::ServerShutdown));
        }
        if let Err(error) = result {
            return stop(stream, delivered, error);
        }
        observation::write(stream, Message::SnapshotEnd(cursor, index))?;
    } else {
        observation::write(stream, Message::Resumed(cursor))?;
    }
    deliver_live(stream, gate, &mut subscription, &mut wake_reader, cursor.cut)
}

fn deliver_live(
    stream: &mut UnixStream,
    gate: &ShutdownGate,
    subscription: &mut crate::pane_stream::Subscription,
    wake_reader: &mut UnixStream,
    start: crate::terminal::CheckpointCut,
) -> io::Result<()> {
    let mut delivered = start;
    let mut deadline = None;
    loop {
        if gate.is_closing() {
            deadline.get_or_insert_with(|| Instant::now() + WRITE_TIMEOUT);
        }
        let mut writer = LiveWriter { stream, deadline };
        match subscription.next() {
            Ok(Some(record)) => {
                if let Event::End { drained } = record.event() {
                    if !drained && gate.is_closing() {
                        return observation::write(&mut writer, Message::Terminated(delivered, Termination::ServerShutdown));
                    }
                    return observation::write(&mut writer, Message::Terminated(record.cut(), Termination::PaneGone { drained: *drained }));
                }
                observation::write(&mut writer, Message::Record(record.cut(), record.start(), record.event().clone()))?;
                delivered = record.cut();
            }
            Ok(None) if deadline.is_some() => {
                return observation::write(&mut writer, Message::Terminated(delivered, Termination::ServerShutdown));
            }
            Ok(None) => {
                if !wait(stream, wake_reader, gate)? {
                    if gate.is_closing() {
                        continue;
                    }
                    stream.set_read_timeout(Some(WRITE_TIMEOUT))?;
                    if let Ok(Message::Terminated(cut, Termination::Budget)) = observation::read(stream)
                        && cut.incarnation == start.incarnation
                        && (start.sequence..=delivered.sequence).contains(&cut.sequence)
                    {
                        let _ = stream.shutdown(std::net::Shutdown::Write);
                    }
                    return Ok(());
                }
            }
            Err(error) => return stop(&mut writer, delivered, error),
        }
    }
}

struct LiveWriter<'a> {
    stream: &'a mut UnixStream,
    deadline: Option<Instant>,
}

impl Write for LiveWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(deadline) = self.deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_write_timeout(Some(remaining))?;
        }
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn stop(stream: &mut impl Write, cut: crate::terminal::CheckpointCut, error: Refusal) -> io::Result<()> {
    let message = match error {
        Refusal::Lagged => Message::Terminated(cut, Termination::Lagged),
        Refusal::Budget => Message::Terminated(cut, Termination::Budget),
        error => Message::Error(error),
    };
    observation::write(stream, message)
}

fn daemon_id() -> io::Result<[u64; 2]> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok([
        u64::from_le_bytes(bytes[..8].try_into().unwrap()),
        u64::from_le_bytes(bytes[8..].try_into().unwrap()),
    ])
}

fn wait(stream: &UnixStream, wake: &mut UnixStream, gate: &ShutdownGate) -> io::Result<bool> {
    let mut fds = [stream.as_raw_fd(), wake.as_raw_fd(), gate.wake.read.as_raw_fd()]
        .map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
    loop {
        // SAFETY: fds is a live fixed-size pollfd array.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) } >= 0 {
            break;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    if fds[0].revents != 0 || fds[2].revents != 0 {
        return Ok(false);
    }
    let _ = wake.read(&mut [0; 8192]);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Size;
    use crate::pane_stream::Sequencer;

    #[test]
    fn shutdown_delivers_queued_output_and_drained_end() {
        let gate = ShutdownGate::new().unwrap();
        let (mut daemon, mut observer) = UnixStream::pair().unwrap();
        observer.set_read_timeout(Some(WRITE_TIMEOUT)).unwrap();
        let (mut wake, _) = UnixStream::pair().unwrap();
        let terminal = PaneTerminal::new(Size::default(), 100);
        let mut sequencer = Sequencer::new(7);
        let (mut subscription, snapshot) = sequencer.fresh(&terminal, &Admission::default()).unwrap();
        let start = snapshot.cut();
        drop(snapshot);
        sequencer.output(b"last output");
        sequencer.end(true);
        gate.begin_close(super::super::SocketAfterClose::Leave);

        deliver_live(&mut daemon, &gate, &mut subscription, &mut wake, start).unwrap();
        assert!(matches!(observation::read(&mut observer).unwrap(),
            Message::Record(_, 0, Event::Output(bytes)) if bytes.as_ref() == b"last output"));
        assert!(matches!(observation::read(&mut observer).unwrap(),
            Message::Terminated(_, Termination::PaneGone { drained: true })));
    }
}
