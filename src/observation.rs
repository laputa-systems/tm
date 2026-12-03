use crate::pane_stream::{Event, Refusal};
pub use crate::pane_stream::Termination;
use crate::protocol::observation::{self, BACKEND, Cursor, Message, Observe};
use crate::protocol::{PROTOCOL_VERSION, Request, encode_request, read_version, write_version};
use crate::terminal::{MAX_CHECKPOINT_BYTES, PaneTerminal, REPLICA_BUDGET, TerminalCheckpointV1};
use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

const WIRE_ALLOWANCE: usize = 1024 * 1024;
const SUMMARY_LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejection {
    Busy,
    Limit,
    SnapshotTooLarge,
    ResyncRequired,
    Ended,
    UnsupportedBackend,
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for Rejection {}

type Point = (u16, u16);

pub struct Observer {
    socket: UnixStream,
    cursor: Cursor,
    pane: u64,
    terminal: PaneTerminal,
    history_policy: Option<usize>,
    viewport: usize,
    selection: Option<(Point, Point)>,
    ended: bool,
}

impl std::fmt::Debug for Observer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Observer").field("pane", &self.pane)
            .field("cursor", &self.cursor).field("ended", &self.ended).finish_non_exhaustive()
    }
}

impl Observer {
    pub fn connect(socket: &Path, pane: u64, timeout: Duration) -> io::Result<Self> {
        let mut socket = request(socket, pane, None, timeout)?;
        let (cursor, history_limit) = match read(&mut socket)? {
            Message::SnapshotBegin(cursor, history_limit) => (cursor, history_limit),
            Message::Terminated(_, reason) => return Err(io::Error::other(reason)),
            _ => return Err(invalid("expected snapshot begin")),
        };
        if cursor.backend != BACKEND {
            return Err(invalid("unexpected checkpoint backend"));
        }
        let mut encoded = Vec::new();
        let mut count = 0;
        loop {
            match read(&mut socket)? {
                Message::SnapshotChunk(index, bytes)
                    if index == count && bytes.len() <= MAX_CHECKPOINT_BYTES - encoded.len() =>
                {
                    encoded.extend_from_slice(&bytes);
                    count += 1;
                }
                Message::SnapshotEnd(end, chunks) if end == cursor && chunks == count => break,
                Message::Terminated(cut, reason) if cut == cursor.cut => return Err(io::Error::other(reason)),
                _ => return Err(invalid("invalid checkpoint chunk or fence")),
            }
        }
        let limit = REPLICA_BUDGET.saturating_sub(encoded.capacity() + WIRE_ALLOWANCE);
        let checkpoint = TerminalCheckpointV1::decode_bounded(&encoded, limit)
            .filter(|checkpoint| checkpoint.cut() == cursor.cut)
            .ok_or_else(|| invalid("invalid or oversized checkpoint"))?;
        drop(encoded);
        let mut terminal = checkpoint.into_terminal();
        let size = terminal.replica_size();
        if PaneTerminal::replica_history_limit(size, 0).is_none() {
            let _ = observation::write(&mut socket, Message::Terminated(cursor.cut, Termination::Budget));
            return Err(io::Error::other(Termination::Budget));
        }
        let screen = terminal.parser.screen();
        if screen.primary_scrollback_capacity() != history_limit || !screen.primary_history_fits_width()
            || PaneTerminal::replica_capacity(size.cols(), size.rows(), history_limit).is_none()
        {
            return Err(invalid("invalid snapshot history capacity"));
        }
        terminal.parser.bound_replica_metadata();
        Ok(Self {
            socket,
            cursor,
            pane,
            terminal,
            history_policy: Some(history_limit),
            viewport: 0,
            selection: None,
            ended: false,
        })
    }

    pub fn reconnect(&mut self, socket: &Path, timeout: Duration) -> io::Result<()> {
        let mut connection = request(socket, self.pane, Some(self.cursor), timeout)?;
        match read(&mut connection)? {
            Message::Resumed(cursor) if cursor == self.cursor => {}
            Message::Terminated(cut, reason) if cut == self.cursor.cut => return Err(io::Error::other(reason)),
            _ => return Err(invalid("invalid resume fence")),
        }
        self.socket = connection;
        self.ended = false;
        Ok(())
    }

    pub fn history_policy(&self) -> Option<usize> {
        self.history_policy
    }

    pub fn advance(&mut self) -> io::Result<bool> {
        if self.ended {
            return Ok(false);
        }
        let result = self.apply_next();
        if !matches!(result, Ok(true)) {
            self.ended = true;
            let _ = self.socket.shutdown(std::net::Shutdown::Both);
        }
        result
    }

    fn apply_next(&mut self) -> io::Result<bool> {
        let (cut, start, event) = match read(&mut self.socket)? {
            Message::Record(cut, start, event) => (cut, start, event),
            Message::Terminated(cut, reason @ Termination::PaneGone { drained }) => {
                let before = self.cursor.cut;
                if before.sequence.checked_add(1) != Some(cut.sequence)
                    || (crate::terminal::CheckpointCut { sequence: before.sequence, ..cut }) != before
                {
                    return Err(invalid("invalid pane end fence"));
                }
                self.cursor.cut = cut;
                return if drained { Ok(false) } else { Err(io::Error::other(reason)) };
            }
            Message::Terminated(cut, reason) if cut == self.cursor.cut => {
                return Err(io::Error::other(reason));
            }
            _ => return Err(invalid("expected observation record")),
        };
        let before = self.cursor.cut;
        let resize = matches!(event, Event::Resize(..));
        if before.incarnation != cut.incarnation
            || before.sequence.checked_add(1) != Some(cut.sequence)
            || before.byte_offset != start
            || before.geometry_epoch.checked_add(u64::from(resize)) != Some(cut.geometry_epoch)
        {
            return Err(invalid("observation sequence or fence mismatch"));
        }
        match event {
            Event::Output(bytes) => self.terminal.feed_replica(&bytes),
            Event::Resize(size, limit) => {
                if PaneTerminal::replica_history_limit(size, 0).is_none() {
                    let _ = observation::write(&mut self.socket, Message::Terminated(before, Termination::Budget));
                    return Err(io::Error::other(Termination::Budget));
                }
                let limit = limit.filter(|&limit| PaneTerminal::replica_capacity(size.cols(), size.rows(), limit).is_some())
                    .ok_or_else(|| invalid("invalid resize history capacity"))?;
                self.terminal.resize_replica(size, limit);
                self.history_policy = Some(limit);
            }
            Event::Control(control) => self.terminal.apply_control(control),
            Event::HistoryPolicy(limit) => {
                let size = self.terminal.replica_size();
                if PaneTerminal::replica_capacity(size.cols(), size.rows(), limit).is_none() {
                    return Err(invalid("invalid live history capacity"));
                }
                self.terminal.limit_replica_history(limit);
                self.history_policy = Some(limit);
            }
            Event::End { .. } => return Err(invalid("unexpected pane end record")),
        }
        self.cursor.cut = cut;
        Ok(true)
    }

    pub fn scroll_to(&mut self, rows: usize) {
        self.viewport = rows;
    }

    pub fn select(&mut self, start: (u16, u16), end: (u16, u16)) {
        self.selection = Some((start.min(end), start.max(end)));
    }

    pub fn summary(&self) -> String {
        let screen = self.terminal.parser.screen();
        summarize(screen.viewport_rows(self.viewport, 0, screen.size().1.get()))
    }

    pub fn selected_text(&self) -> Option<String> {
        let ((first_row, first_col), (last_row, last_col)) = self.selection?;
        let screen = self.terminal.parser.screen();
        let (rows, cols) = screen.size();
        if last_row >= rows.get() || first_col >= cols.get() || last_col > cols.get() {
            return None;
        }
        let selected = (first_row..=last_row).map(|row| {
            let start = if row == first_row { first_col } else { 0 };
            let end = if row == last_row { last_col } else { cols.get() };
            screen.viewport_rows(self.viewport, start, end.saturating_sub(start))
                .nth(usize::from(row)).unwrap_or_default()
        });
        Some(summarize(selected))
    }
}

fn request(path: &Path, pane: u64, resume: Option<Cursor>, timeout: Duration) -> io::Result<UnixStream> {
    let mut socket = UnixStream::connect(path)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    write_version(&mut socket)?;
    if read_version(&mut socket)? != PROTOCOL_VERSION {
        return Err(invalid("unsupported daemon protocol"));
    }
    let request = Request::ObservePaneV1(Observe { pane, backend: BACKEND, resume });
    socket.write_all(&encode_request(&request, None)?)?;
    Ok(socket)
}

fn read(socket: &mut UnixStream) -> io::Result<Message> {
    match observation::read(socket)? {
        Message::Error(error) => Err(io::Error::other(match error {
            Refusal::Busy => Rejection::Busy,
            Refusal::Limit => Rejection::Limit,
            Refusal::SnapshotTooLarge => Rejection::SnapshotTooLarge,
            Refusal::ResyncRequired => Rejection::ResyncRequired,
            Refusal::Ended => Rejection::Ended,
            Refusal::UnsupportedBackend => Rejection::UnsupportedBackend,
            Refusal::Lagged | Refusal::Budget => return Err(invalid("termination requires a fence")),
        })),
        message => Ok(message),
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn summarize(rows: impl Iterator<Item = String>) -> String {
    let mut safe = String::new();
    for row in rows {
        for ch in row.chars() {
            let escaped = ch.escape_default();
            if escaped.len() > SUMMARY_LIMIT - safe.len() {
                return safe;
            }
            safe.extend(escaped);
        }
        if safe.len() == SUMMARY_LIMIT {
            break;
        }
        safe.push('\n');
    }
    safe.truncate(safe.trim_end_matches('\n').len());
    safe
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Size;
    use crate::terminal::TerminalControl;

    fn check_resize_history_against_unclamped(growing: bool) {
        let cols = 4000;
        let tallest = (1..200)
            .take_while(|&rows| PaneTerminal::replica_history_limit(Size::new(cols, rows), 0).is_some())
            .last().unwrap();
        let tall = Size::new(cols, tallest);
        let short = Size::new(cols, tallest - 10);
        let (old, new) = if growing { (short, tall) } else { (tall, short) };
        let old_limit = PaneTerminal::replica_history_limit(old, 10_000).unwrap();
        let new_limit = PaneTerminal::replica_history_limit(new, 10_000).unwrap();
        assert!(PaneTerminal::replica_history_limit(tall, 10_000).unwrap() < 10);

        let (socket, mut peer) = UnixStream::pair().unwrap();
        let mut terminal = PaneTerminal::new(old, old_limit);
        terminal.parser.bound_replica_metadata();
        let mut unclamped = PaneTerminal::new(old, 10_000);
        for line in 0..usize::from(old.rows()) + old_limit - 1 {
            let text = format!("ROW_{line:04}\r\n");
            terminal.feed_replica(text.as_bytes());
            unclamped.feed_replica(text.as_bytes());
        }
        assert_eq!(terminal.parser.screen().scrollback_len(), old_limit);
        assert_eq!(unclamped.parser.screen().scrollback_len(), old_limit);
        let mut observer = Observer {
            socket,
            cursor: Cursor { daemon: [0; 2], backend: BACKEND, cut: Default::default() },
            pane: 0,
            terminal,
            history_policy: Some(old_limit),
            viewport: 0,
            selection: None,
            ended: false,
        };
        let cut = crate::terminal::CheckpointCut { sequence: 1, geometry_epoch: 1, ..Default::default() };
        observation::write(&mut peer, Message::Record(cut, 0, Event::Resize(new, Some(new_limit)))).unwrap();
        unclamped.apply_control(TerminalControl::Resize(new));
        assert!(observer.advance().unwrap());
        assert_eq!(observer.history_policy(), Some(new_limit));
        let actual = observer.terminal.parser.screen();
        let expected = unclamped.parser.screen();
        let kept = expected.scrollback_len().min(new_limit);
        assert_eq!(actual.scrollback_len(), kept, "retained history row count");
        for offset in [0, kept] {
            assert!(actual.viewport_rows(offset, 0, cols).eq(expected.viewport_rows(offset, 0, cols)),
                "viewport differs from unclamped resize at offset {offset}");
        }
    }

    #[test]
    fn growing_replica_pulls_history_before_lowering_limit() {
        check_resize_history_against_unclamped(true);
    }

    #[test]
    fn shrinking_replica_raises_limit_before_pushing_history() {
        check_resize_history_against_unclamped(false);
    }

    #[test]
    fn selection_may_end_at_the_exclusive_right_edge() {
        let (socket, _peer) = UnixStream::pair().unwrap();
        let mut terminal = PaneTerminal::new(crate::model::Size::new(4, 2), 0);
        terminal.feed_replica(b"abcd");
        let mut observer = Observer {
            socket,
            cursor: Cursor { daemon: [0; 2], backend: BACKEND, cut: Default::default() },
            pane: 0,
            terminal,
            history_policy: None,
            viewport: 0,
            selection: None,
            ended: false,
        };
        observer.select((0, 0), (0, 4));
        assert_eq!(observer.selected_text().as_deref(), Some("abcd"));
        observer.select((0, 0), (0, 5));
        assert_eq!(observer.selected_text(), None);
    }
}
