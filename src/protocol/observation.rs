use super::{Decoder, invalid_data, put_size, read_frame_limited, write_frame};
use crate::pane_stream::{Event, Refusal, Termination};
use crate::terminal::{CheckpointCut, TerminalControl};
use std::io::{self, Read, Write};

pub(crate) const BACKEND: u32 = 1;
pub(crate) const PAYLOAD: usize = 16 * 1024;
const FRAME: usize = PAYLOAD + 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cursor {
    pub(crate) daemon: [u64; 2],
    pub(crate) backend: u32,
    pub(crate) cut: CheckpointCut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Observe {
    pub(crate) pane: u64,
    pub(crate) backend: u32,
    pub(crate) resume: Option<Cursor>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Message {
    Error(Refusal),
    SnapshotBegin(Cursor, usize),
    SnapshotChunk(u32, Vec<u8>),
    SnapshotEnd(Cursor, u32),
    Resumed(Cursor),
    Record(CheckpointCut, u64, Event),
    Terminated(CheckpointCut, Termination),
}

fn put_cut(bytes: &mut Vec<u8>, cut: CheckpointCut) {
    for field in [cut.incarnation, cut.sequence, cut.byte_offset, cut.geometry_epoch] {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
}

pub(super) fn put_cursor(bytes: &mut Vec<u8>, cursor: Cursor) {
    for field in cursor.daemon {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
    bytes.extend_from_slice(&cursor.backend.to_le_bytes());
    put_cut(bytes, cursor.cut);
}

pub(crate) fn write(stream: &mut impl Write, message: Message) -> io::Result<()> {
    let mut payload = Vec::new();
    match message {
        Message::Error(error) => {
            payload.extend_from_slice(&[1, match error {
                Refusal::Busy => 1,
                Refusal::Limit => 2,
                Refusal::SnapshotTooLarge => 3,
                Refusal::ResyncRequired => 4,
                Refusal::Ended => 5,
                Refusal::UnsupportedBackend => 6,
                Refusal::Lagged | Refusal::Budget => return Err(invalid_data("live termination requires a fence")),
            }]);
        }
        Message::SnapshotBegin(cursor, history_limit) => {
            payload.push(2);
            put_cursor(&mut payload, cursor);
            payload.extend_from_slice(&(history_limit as u64).to_le_bytes());
        }
        Message::SnapshotChunk(index, bytes) => {
            payload.push(3);
            payload.extend_from_slice(&index.to_le_bytes());
            put_payload(&mut payload, &bytes)?;
        }
        Message::SnapshotEnd(cursor, count) => {
            payload.push(4);
            put_cursor(&mut payload, cursor);
            payload.extend_from_slice(&count.to_le_bytes());
        }
        Message::Resumed(cursor) => {
            payload.push(5);
            put_cursor(&mut payload, cursor);
        }
        Message::Record(after, start, event) => {
            payload.push(6);
            put_cut(&mut payload, after);
            payload.extend_from_slice(&start.to_le_bytes());
            match event {
                Event::Output(bytes) => {
                    payload.push(1);
                    put_payload(&mut payload, &bytes)?;
                }
                Event::Resize(size, history_limit) => {
                    payload.push(2);
                    put_size(&mut payload, size);
                    payload.extend_from_slice(&history_limit.map_or(u64::MAX, |limit| limit as u64).to_le_bytes());
                }
                Event::Control(TerminalControl::Resize(_)) => return Err(invalid_data("resize requires a history limit")),
                Event::Control(TerminalControl::Reset) => payload.push(3),
                Event::Control(TerminalControl::ClearHistory) => payload.push(4),
                Event::HistoryPolicy(limit) => {
                    payload.push(5);
                    payload.extend_from_slice(&(limit as u64).to_le_bytes());
                }
                Event::End { .. } => return Err(invalid_data("pane end requires a termination frame")),
            }
        }
        Message::Terminated(cut, reason) => {
            payload.push(7);
            put_cut(&mut payload, cut);
            payload.push(match reason {
                Termination::Budget => 1,
                Termination::Lagged => 2,
                Termination::PaneGone { drained: false } => 3,
                Termination::PaneGone { drained: true } => 4,
                Termination::ServerShutdown => 5,
            });
        }
    }
    write_frame(stream, &payload)
}

fn put_payload(out: &mut Vec<u8>, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > PAYLOAD {
        return Err(invalid_data("invalid observation payload length"));
    }
    out.extend_from_slice(bytes);
    Ok(())
}

fn rest(decoder: &mut Decoder<'_>) -> io::Result<Vec<u8>> {
    let bytes = &decoder.bytes[decoder.offset..];
    if bytes.is_empty() || bytes.len() > PAYLOAD {
        return Err(invalid_data("invalid observation payload length"));
    }
    decoder.offset = decoder.bytes.len();
    Ok(bytes.to_vec())
}

fn history_limit(limit: u64) -> io::Result<usize> {
    usize::try_from(limit).map_err(|_| invalid_data("invalid history limit"))
}

pub(crate) fn read(stream: &mut impl Read) -> io::Result<Message> {
    let frame = read_frame_limited(stream, FRAME)?;
    let mut input = Decoder::new(&frame);
    let message = match input.byte()? {
        1 => Message::Error(match input.byte()? {
            1 => Refusal::Busy,
            2 => Refusal::Limit,
            3 => Refusal::SnapshotTooLarge,
            4 => Refusal::ResyncRequired,
            5 => Refusal::Ended,
            6 => Refusal::UnsupportedBackend,
            _ => return Err(invalid_data("unknown observation refusal")),
        }),
        2 => Message::SnapshotBegin(input.cursor()?, history_limit(input.u64()?)?),
        3 => Message::SnapshotChunk(input.u32()?, rest(&mut input)?),
        4 => Message::SnapshotEnd(input.cursor()?, input.u32()?),
        5 => Message::Resumed(input.cursor()?),
        6 => {
            let cut = input.cut()?;
            let start = input.u64()?;
            let event = match input.byte()? {
                1 => Event::Output(rest(&mut input)?.into_boxed_slice()),
                2 => {
                    let cols = input.u16()?;
                    let rows = input.u16()?;
                    let size = crate::model::Size::new(cols, rows);
                    if size.cols() != cols || size.rows() != rows || cols == 0 || rows == 0 {
                        return Err(invalid_data("invalid observation geometry"));
                    }
                    let limit = input.u64()?;
                    Event::Resize(size, (limit != u64::MAX).then(|| history_limit(limit)).transpose()?)
                }
                3 => Event::Control(TerminalControl::Reset),
                4 => Event::Control(TerminalControl::ClearHistory),
                5 => Event::HistoryPolicy(history_limit(input.u64()?)?),
                _ => return Err(invalid_data("unknown observation event")),
            };
            let len = match &event {
                Event::Output(bytes) => bytes.len(),
                _ => 0,
            };
            if start.checked_add(len as u64) != Some(cut.byte_offset) {
                return Err(invalid_data("invalid observation byte fence"));
            }
            Message::Record(cut, start, event)
        }
        7 => Message::Terminated(input.cut()?, match input.byte()? {
            1 => Termination::Budget,
            2 => Termination::Lagged,
            3 => Termination::PaneGone { drained: false },
            4 => Termination::PaneGone { drained: true },
            5 => Termination::ServerShutdown,
            _ => return Err(invalid_data("unknown observation termination reason")),
        }),
        _ => return Err(invalid_data("unknown observation message")),
    };
    input.finish()?;
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_header_announces_effective_history() {
        let cursor = Cursor { daemon: [0, 0], backend: BACKEND, cut: CheckpointCut::default() };
        let mut wire = Vec::new();
        write(&mut wire, Message::SnapshotBegin(cursor, 2_500)).unwrap();
        assert_eq!(&wire[..5], &[61, 0, 0, 0, 2]);
        assert_eq!(&wire[57..], &2_500_u64.to_le_bytes());
        assert_eq!(read(&mut wire.as_slice()).unwrap(), Message::SnapshotBegin(cursor, 2_500));
        wire[0] = 53;
        assert!(read(&mut &wire[..57]).is_err());
    }

    #[test]
    fn observation_chunk_golden_and_malformed_frames() {
        let mut wire = Vec::new();
        write(&mut wire, Message::SnapshotChunk(5, vec![0, 255])).unwrap();
        assert_eq!(wire, [7, 0, 0, 0, 3, 5, 0, 0, 0, 0, 255]);
        assert_eq!(read(&mut wire.as_slice()).unwrap(), Message::SnapshotChunk(5, vec![0, 255]));
        assert!(read(&mut &wire[..wire.len() - 1]).is_err());
        assert!(read(&mut ((FRAME + 1) as u32).to_le_bytes().as_slice()).is_err());
        assert!(read(&mut [2, 0, 0, 0, 1, 255].as_slice()).is_err());
        assert!(read(&mut [5, 0, 0, 0, 3, 0, 0, 0, 0].as_slice()).is_err());
    }

    #[test]
    fn observation_termination_wire_reasons() {
        let cut = CheckpointCut { incarnation: 9, sequence: 2, byte_offset: 6, geometry_epoch: 1 };
        let reasons = [
            Termination::Budget, Termination::Lagged,
            Termination::PaneGone { drained: false }, Termination::PaneGone { drained: true },
            Termination::ServerShutdown,
        ];
        for (index, reason) in reasons.into_iter().enumerate() {
            let mut wire = Vec::new();
            write(&mut wire, Message::Terminated(cut, reason)).unwrap();
            assert_eq!(&wire[..5], &[34, 0, 0, 0, 7]);
            assert_eq!(wire[37] as usize, index + 1);
            assert_eq!(read(&mut wire.as_slice()).unwrap(), Message::Terminated(cut, reason));
            wire[37] = 255;
            assert!(read(&mut wire.as_slice()).is_err());
        }
    }
}
