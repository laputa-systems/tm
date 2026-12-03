use super::{MAX_PENDING_BYTES, OutputState, PaneTerminal, Parser, TerminalMetadata};

pub(crate) struct TerminalCheckpointV1 {
    terminal: PaneTerminal,
    cut: CheckpointCut,
}

impl TerminalCheckpointV1 {
    pub(crate) fn after_effects(terminal: &PaneTerminal) -> Self {
        Self::at_cut(terminal, CheckpointCut::default())
    }

    pub(crate) fn at_cut(terminal: &PaneTerminal, cut: CheckpointCut) -> Self {
        Self {
            terminal: terminal.fork(),
            cut,
        }
    }

    pub(crate) fn observation_at_cut(terminal: &PaneTerminal, cut: CheckpointCut, history_limit: usize) -> Self {
        let mut checkpoint = Self::at_cut(terminal, cut);
        checkpoint.terminal.limit_replica_history(history_limit);
        checkpoint
    }

    pub(crate) fn retained_bytes(terminal: &PaneTerminal, limit: usize) -> Option<usize> {
        let sidecar = Self::sidecar_bytes(terminal);
        let parser = terminal.parser.retained_bytes(limit.checked_sub(sidecar)?)?;
        Some(sidecar + parser)
    }

    fn sidecar_bytes(terminal: &PaneTerminal) -> usize {
        let state = &terminal.output_state;
        std::mem::size_of::<Self>() - std::mem::size_of::<Parser>()
            + state.pending.capacity()
            + state.last_printed.as_ref().map_or(0, Vec::capacity)
    }

    pub(crate) fn restore(&self) -> PaneTerminal {
        self.terminal.fork()
    }

    pub(crate) fn into_terminal(self) -> PaneTerminal {
        self.terminal
    }

    pub(crate) fn history_floor(&self) -> usize {
        self.terminal.history_floor
    }

    pub(crate) fn cut(&self) -> CheckpointCut {
        self.cut
    }
}

const IDENTITY: &[u8] = b"tm/terminal-checkpoint/1/vt100-0.18.1/vte-0.15.0/schema-1\0";
pub(crate) const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct CheckpointCut {
    pub(crate) incarnation: u64,
    pub(crate) sequence: u64,
    pub(crate) byte_offset: u64,
    pub(crate) geometry_epoch: u64,
}

impl TerminalCheckpointV1 {
    #[cfg(test)]
    pub(crate) fn encode(&self) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        self.write(&mut |part| {
            bytes.extend_from_slice(part);
            Some(())
        })?;
        Some(bytes)
    }

    pub(crate) fn write(&self, sink: &mut dyn FnMut(&[u8]) -> Option<()>) -> Option<()> {
        let terminal = &self.terminal;
        let screen = terminal.parser.screen();
        let state = &terminal.output_state;
        let mut remaining = MAX_BYTES;
        let mut write = |part: &[u8]| {
            remaining = remaining.checked_sub(part.len())?;
            sink(part)
        };
        write(IDENTITY)?;
        for value in [
            self.cut.incarnation,
            self.cut.sequence,
            self.cut.byte_offset,
            self.cut.geometry_epoch,
            u64::try_from(terminal.history_floor).ok()?,
            u64::try_from(screen.scrollback_len()).ok()?,
        ] {
            write(&value.to_le_bytes())?;
        }
        write(&screen.size().0.get().to_le_bytes())?;
        write(&screen.size().1.get().to_le_bytes())?;
        let flags = u8::from(state.wrap)
            | u8::from(state.focus_events) << 1
            | u8::from(state.extended_keys) << 2;
        write(&[flags])?;
        write(&u32::try_from(state.pending.len()).ok()?.to_le_bytes())?;
        write(&state.pending)?;
        let last = state.last_printed.as_deref().unwrap_or_default();
        write(&[u8::try_from(last.len()).ok()?])?;
        write(last)?;
        terminal.parser.write_checkpoint(&mut write)
    }

    #[cfg(test)]
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        Self::decode_bounded(bytes, usize::MAX)
    }

    pub(crate) fn decode_bounded(bytes: &[u8], limit: usize) -> Option<Self> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let mut input = Reader(bytes.strip_prefix(IDENTITY)?);
        let cut = CheckpointCut {
            incarnation: u64::from_le_bytes(input.array()?),
            sequence: u64::from_le_bytes(input.array()?),
            byte_offset: u64::from_le_bytes(input.array()?),
            geometry_epoch: u64::from_le_bytes(input.array()?),
        };
        let history_floor = usize::try_from(u64::from_le_bytes(input.array()?)).ok()?;
        let retained = usize::try_from(u64::from_le_bytes(input.array()?)).ok()?;
        let rows = u16::from_le_bytes(input.array()?);
        let cols = u16::from_le_bytes(input.array()?);
        let [flags] = input.array()?;
        if flags & !7 != 0 || history_floor > retained {
            return None;
        }
        let pending_len = usize::try_from(u32::from_le_bytes(input.array()?)).ok()?;
        if pending_len > MAX_PENDING_BYTES {
            return None;
        }
        let pending = input.take(pending_len)?;
        let [last_len] = input.array::<1>()?;
        if last_len > 4 {
            return None;
        }
        let last = input.take(usize::from(last_len))?;
        if !last.is_empty() && std::str::from_utf8(last).ok()?.chars().count() != 1 {
            return None;
        }
        let budget = limit.checked_sub(pending.len() + last.len() + std::mem::size_of::<Self>())?;
        let parser = Parser::decode_checkpoint_bounded(input.0, budget)?;
        let screen = parser.screen();
        let (height, width) = screen.size();
        if screen.scrollback_len() != retained || (rows, cols) != (height.get(), width.get()) {
            return None;
        }
        Some(Self {
            cut,
            terminal: PaneTerminal {
                parser,
                history_floor,
                output_state: OutputState {
                    pending: pending.to_vec(),
                    last_printed: (!last.is_empty()).then(|| last.to_vec()),
                    wrap: flags & 1 != 0,
                    focus_events: flags & 2 != 0,
                    extended_keys: flags & 4 != 0,
                    audible_bell: false,
                    query_replies: Vec::new(),
                    metadata: TerminalMetadata::default(),
                },
            },
        })
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(bytes)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Size;
    use crate::terminal::TerminalControl;

    fn drain(terminal: &mut PaneTerminal) -> (bool, Vec<u8>, Option<String>, Option<String>) {
        let output = &mut terminal.output_state;
        let metadata = output.take_metadata();
        (output.take_audible_bell(), output.take_query_replies(), metadata.title, metadata.path)
    }

    #[test]
    fn replica_feed_and_restore_do_not_produce_terminal_effects() {
        let mut terminal = PaneTerminal::new(Size::new(80, 24), 100);
        let bytes = b"visible\x07\x1b]2;private title\x07\x1b]52;c;YQ==\x07\x1b[c";
        terminal.feed(bytes);
        let checkpoint = TerminalCheckpointV1::after_effects(&terminal);
        let mut replica = TerminalCheckpointV1::decode(&checkpoint.encode().unwrap()).unwrap().into_terminal();
        let (bell, replies, title, _) = drain(&mut terminal);
        assert!(bell);
        assert_eq!(replies, b"\x1b[?1;2c");
        assert_eq!(title.as_deref(), Some("private title"));
        assert_eq!(drain(&mut replica), (false, Vec::new(), None, None));
        replica.feed_replica(bytes);
        terminal.feed(bytes);
        assert_eq!(drain(&mut replica), (false, Vec::new(), None, None));
        assert_eq!(replica.parser.screen().contents(), terminal.parser.screen().contents());
    }

    #[test]
    fn snapshot_encoding_stops_at_first_rejected_fragment() {
        let mut terminal = PaneTerminal::new(Size::new(120, 40), 10_000);
        for _ in 0..10_040 {
            terminal.feed(b"The bounded snapshot includes history without allocating encoded rows.\r\n");
        }
        let charge = TerminalCheckpointV1::retained_bytes(&terminal, 64 * 1024 * 1024).unwrap();
        assert!(charge > 20 * 1024 * 1024);
        assert_eq!(TerminalCheckpointV1::retained_bytes(&terminal, charge), Some(charge));
        assert_eq!(TerminalCheckpointV1::retained_bytes(&terminal, charge - 1), None);
        let checkpoint = TerminalCheckpointV1::after_effects(&terminal);
        let mut count = 0;
        assert!(checkpoint.write(&mut |fragment| {
            assert!(count < 16 * 1024);
            count += fragment.len();
            (count < 16 * 1024).then_some(())
        }).is_none());
        assert!(count >= 16 * 1024);
        let mut encoded = Vec::new();
        assert!(checkpoint.write(&mut |fragment| {
            encoded.extend_from_slice(fragment);
            Some(())
        }).is_some());
        let restored = TerminalCheckpointV1::decode(&encoded).unwrap().into_terminal();
        assert_eq!(restored.parser.screen().scrollback_len(), 10_000);
        assert_eq!(restored.parser.screen().contents(), terminal.parser.screen().contents());
    }

    #[test]
    fn every_byte_cut_preserves_terminal_continuation() {
        let cases: &[&[u8]] = &[
            b"\x1b(BQ",
            "A中e\u{301}🤍\x1b[2b".as_bytes(),
            b"A\x1b[38:2:1:2:3mB\x1b[2D\x1b[6n",
            b"\x1b]2;title\x1b\\\x1b]7;file:///a%20b\x07\x1b]8;id=link;https://example.test\x07A\tB\x1b]8;;\x07",
            b"\x1bP1;23qignored\x1b\\POST",
            b"123456789012\x1b7A\x1b8B\x1b[2;3r\x1b[?6hC\x1b[2;2H  \x1b[1K",
            b"\x1b[?1004h\x1b[>4;2m\x1b[?7l\x1b[?1049hALT\x1b[?1049lPRIMARY\x07",
        ];
        for bytes in cases {
            for cut in 0..=bytes.len() {
                let mut continuous = PaneTerminal::new(Size::new(12, 4), 8);
                continuous.feed(b"\r\nhistory\r\nold\r\n\x1b[31mfirst\x1b[m\r\nnext\r\nlast\r\n");
                continuous.feed(&bytes[..cut]);
                let _ = drain(&mut continuous);
                let checkpoint = TerminalCheckpointV1::after_effects(&continuous);
                let mut fork = checkpoint.restore();
                let encoded = checkpoint.encode().expect("encode checkpoint");
                let mut restored = TerminalCheckpointV1::decode(&encoded)
                    .expect("restore checkpoint")
                    .into_terminal();
                assert_eq!(drain(&mut restored), (false, Vec::new(), None, None));
                for terminal in [&mut continuous, &mut restored, &mut fork] {
                    terminal.feed(&bytes[cut..]);
                    terminal.apply_control(TerminalControl::Resize(Size::new(15, 7)));
                    terminal.feed(b"\x1b[6nZ");
                }
                let effects = drain(&mut continuous);
                let expected = TerminalCheckpointV1::after_effects(&continuous).encode().unwrap();
                for mut terminal in [restored, fork] {
                    assert_eq!(drain(&mut terminal), effects, "{bytes:?} at {cut}");
                    assert_eq!(
                        TerminalCheckpointV1::after_effects(&terminal).encode().unwrap(),
                        expected,
                        "{bytes:?} at {cut}",
                    );
                }
            }
        }
    }

    #[test]
    fn checkpoint_after_full_history_preserves_width_and_height_growth() {
        let mut terminal = PaneTerminal::new(Size::new(12, 2), 2);
        for row in 0..12 {
            terminal.feed(format!("line {row}\r\n").as_bytes());
        }
        terminal.apply_control(TerminalControl::Resize(Size::new(15, 2)));
        let checkpoint = TerminalCheckpointV1::after_effects(&terminal);
        let encoded = checkpoint.encode().unwrap();
        let mut restored = TerminalCheckpointV1::decode(&encoded).unwrap().into_terminal();
        let original_width = terminal.parser.screen().retained_row(0).unwrap().cells.len();
        assert_ne!(original_width, 15);
        assert_eq!(restored.parser.screen().retained_row(0).unwrap().cells.len(), original_width);
        terminal.apply_control(TerminalControl::Resize(Size::new(15, 8)));
        restored.apply_control(TerminalControl::Resize(Size::new(15, 8)));
        assert_eq!(
            restored.parser.screen().contents_formatted(),
            terminal.parser.screen().contents_formatted(),
        );
        assert!(restored.parser.screen().contents().starts_with("\n\n\n\n"));
    }

    #[test]
    fn malformed_checkpoint_is_rejected_without_a_partial_restore() {
        let terminal = PaneTerminal::new(Size::new(4, 2), 1);
        let encoded = TerminalCheckpointV1::after_effects(&terminal).encode().unwrap();
        for end in 0..encoded.len() {
            assert!(TerminalCheckpointV1::decode(&encoded[..end]).is_none(), "accepted cut {end}");
        }
        let mut trailing = encoded.clone();
        trailing.push(0);
        assert!(TerminalCheckpointV1::decode(&trailing).is_none());
        for (offset, value) in [
            (0, 0),
            (IDENTITY.len() + 48, 255),
            (IDENTITY.len() + 52, 128),
            (IDENTITY.len() + 56, 255),
        ] {
            let mut malformed = encoded.clone();
            malformed[offset] = value;
            assert!(TerminalCheckpointV1::decode(&malformed).is_none(), "accepted byte {offset}");
        }
    }
}
