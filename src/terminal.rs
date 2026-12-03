use std::io;
use std::num::NonZeroU16;
use std::os::fd::AsFd;

use crate::model::{Size, resize_parser_to_rect};
use rustix::termios::{
    OptionalActions, SpecialCodeIndex, Termios, tcgetattr, tcgetwinsize, tcsetattr,
};
use vt100::Parser;

mod checkpoint;
pub(crate) use checkpoint::TerminalCheckpointV1;
pub(crate) use checkpoint::CheckpointCut;
pub(crate) use checkpoint::MAX_BYTES as MAX_CHECKPOINT_BYTES;

const MAX_PENDING_BYTES: usize = 1024 * 1024;
const MAX_CONTROL_SEQUENCE_BYTES: usize = 4096;

pub(crate) struct PaneTerminal {
    pub(crate) parser: Parser,
    pub(crate) output_state: OutputState,
    pub(crate) history_floor: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerminalControl {
    Resize(Size),
    Reset,
    ClearHistory,
}

impl PaneTerminal {
    pub(crate) fn fork(&self) -> Self {
        Self {
            parser: self.parser.fork(),
            output_state: self.output_state.fork(),
            history_floor: self.history_floor,
        }
    }

    pub(crate) fn new(size: Size, history_limit: usize) -> Self {
        Self {
            parser: Parser::new(
                NonZeroU16::new(size.rows().max(1)).unwrap(),
                NonZeroU16::new(size.cols().max(1)).unwrap(),
                history_limit,
            ),
            output_state: OutputState::default(),
            history_floor: 0,
        }
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        self.output_state.process(&mut self.parser, bytes);
    }

    pub(crate) fn feed_replica(&mut self, bytes: &[u8]) {
        self.output_state.process_with_effects(&mut self.parser, bytes, false);
    }

    pub(crate) fn replica_mutation_peak(&self, event: &crate::pane_stream::Event, limit: usize) -> Option<usize> {
        use crate::pane_stream::Event;

        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let (rows, cols) = (usize::from(rows.get()), usize::from(cols.get()));
        let pending = &self.output_state.pending;
        let fixed = std::mem::size_of::<Self>().checked_add(pending.capacity())?.checked_add(4096)?;
        let (cols, growth, history, scratch) = match event {
            Event::Control(TerminalControl::Resize(size)) => {
                let width = cols.max(usize::from(size.cols()));
                let height = rows.max(usize::from(size.rows()));
                let shrink = rows.saturating_sub(usize::from(size.rows()));
                let scratch = if shrink != 0 {
                    fixed.checked_add(rows.checked_mul(cols.checked_mul(64)?.checked_add(64)?)?)?
                } else {
                    fixed
                };
                (width, height.checked_mul(4)?.checked_add(2)?, shrink, scratch)
            }
            Event::Control(TerminalControl::Reset) => (cols, rows.checked_add(1)?, 0, fixed),
            Event::Output(bytes) => {
                let input = pending.len().checked_add(bytes.len())?;
                let scrolled = replica_output_scroll_bound(pending, bytes, rows, cols);
                let history = scrolled.min(screen.primary_scrollback_capacity());
                let growth = rows.checked_mul(2)?.checked_add(history)?.checked_add(2)?;
                let scratch = fixed.checked_add(input.checked_mul(16)?)?
                    .checked_add(cols.checked_add(16)?.checked_mul(rows)?.checked_mul(2)?)?;
                (cols, growth, history, scratch)
            }
            Event::Control(TerminalControl::ClearHistory) | Event::HistoryPolicy(_) | Event::End { .. } => {
                (cols, 0, 0, fixed)
            }
        };
        self.parser.mutation_peak_bytes(cols, growth, history, scratch, limit)
    }

    pub(crate) fn apply_control(&mut self, control: TerminalControl) {
        match control {
            TerminalControl::Resize(size) => {
                if resize_parser_to_rect(&mut self.parser, size.rows(), size.cols()) {
                    self.output_state.reset_transient();
                }
            }
            TerminalControl::Reset => {
                self.output_state = OutputState::default();
                self.parser.process(b"\x1bc");
                self.history_floor = 0;
            }
            TerminalControl::ClearHistory => {
                self.parser.screen_mut().clear_primary_scrollback();
                self.history_floor = 0;
            }
        }
    }
}

fn replica_output_scroll_bound(pending: &[u8], bytes: &[u8], rows: usize, cols: usize) -> usize {
    let mut input = pending.iter().chain(bytes).copied();
    let mut scrolls = 0usize;
    let mut width = 0usize;
    let mut wide = false;
    while let Some(byte) = input.next() {
        match byte {
            0x1b => {
                let mut tail = input.clone();
                let next = tail.next();
                if next == Some(b'[') && let Some((command, count)) = replica_csi(&mut tail) {
                    input = tail;
                    match command {
                        b'm' | b'@' | b'J' | b'K' | b'L' | b'M' | b'P' | b'T' | b'X' | b's' | b't' => continue,
                        b'A'..=b'H' | b'd' | b'f' | b'r' | b'`' | b'u' => scrolls += 1,
                        b'b' => scrolls += 2,
                        b'S' => scrolls += count.max(1).min(rows),
                        _ => scrolls += rows + 2,
                    }
                } else if matches!(next, Some(b'D' | b'E' | b'M' | b'8' | b'c')) {
                    scrolls += usize::from(next != Some(b'c'));
                    input = tail;
                } else if matches!(next, Some(b'7' | b'=' | b'>' | b'g')) {
                    input = tail;
                    continue;
                } else {
                    scrolls += rows + 2;
                }
            }
            b'\t' | 0x0a..=0x0c => scrolls += 1,
            b' '..=b'~' => width += 1,
            0x80..=0xff => {
                width += 1;
                wide = true;
            }
            _ => {}
        }
    }
    let min_wrap_width = cols.saturating_sub(usize::from(wide)).max(1);
    scrolls + width / min_wrap_width + 1
}

fn replica_csi(input: &mut impl Iterator<Item = u8>) -> Option<(u8, usize)> {
    let mut count = 0usize;
    let mut first = true;
    for byte in input {
        match byte {
            b'0'..=b'9' if first => {
                count = count.saturating_mul(10).saturating_add(usize::from(byte - b'0'));
            }
            b'0'..=b'9' => {}
            b';' | b':' => first = false,
            0x40..=0x7e => return Some((byte, count)),
            _ => return None,
        }
    }
    None
}

/// State needed to replay PTY output while preserving terminal sequences that
/// may be split across read boundaries. `vt100` handles the terminal state;
/// this small wrapper only expands DEC REP (`CSI Ps b`), which vt100 does not
/// currently implement.
#[derive(Clone, Debug)]
pub(crate) struct OutputState {
    pending: Vec<u8>,
    last_printed: Option<Vec<u8>>,
    wrap: bool,
    audible_bell: bool,
    focus_events: bool,
    extended_keys: bool,
    query_replies: Vec<u8>,
    metadata: TerminalMetadata,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TerminalMetadata {
    pub(crate) title: Option<String>,
    pub(crate) path: Option<String>,
}

impl TerminalMetadata {
    fn observe(&mut self, sequence: &[u8]) {
        let Some(osc) = sequence.strip_prefix(b"\x1b]") else {
            return;
        };
        let Some(body) = osc.strip_suffix(b"\x07").or_else(|| osc.strip_suffix(b"\x1b\\")) else {
            return;
        };
        if let Some(title) = body.strip_prefix(b"2;") {
            if let Ok(title) = std::str::from_utf8(title) {
                self.title = Some(title.to_owned());
            }
        } else if let Some(path) = body.strip_prefix(b"7;")
            && let Some(path) = decode_osc7_path(path)
        {
            self.path = Some(path);
        }
    }
}

fn decode_osc7_path(value: &[u8]) -> Option<String> {
    let value = std::str::from_utf8(value).ok()?;
    let path = if let Some(rest) = value.strip_prefix("file://") {
        if rest.starts_with('/') {
            rest
        } else {
            rest.find('/').map_or(rest, |start| &rest[start..])
        }
    } else {
        value
    };
    let mut bytes = Vec::with_capacity(path.len());
    let mut characters = path.bytes();
    while let Some(byte) = characters.next() {
        if byte == b'%' {
            let high = char::from(characters.next()?).to_digit(16)? as u8;
            let low = char::from(characters.next()?).to_digit(16)? as u8;
            bytes.push(high * 16 + low);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

impl Default for OutputState {
    fn default() -> Self {
        Self {
            pending: Vec::new(),
            last_printed: None,
            wrap: true,
            audible_bell: false,
            focus_events: false,
            extended_keys: false,
            query_replies: Vec::new(),
            metadata: TerminalMetadata::default(),
        }
    }
}

impl OutputState {
    fn fork(&self) -> Self {
        Self {
            pending: self.pending.clone(),
            last_printed: self.last_printed.clone(),
            wrap: self.wrap,
            focus_events: self.focus_events,
            extended_keys: self.extended_keys,
            ..Self::default()
        }
    }

    pub(crate) fn process(&mut self, parser: &mut Parser, bytes: &[u8]) {
        self.process_with_effects(parser, bytes, true);
    }

    fn process_with_effects(&mut self, parser: &mut Parser, bytes: &[u8], effects: bool) {
        self.pending.extend_from_slice(bytes);
        if self.pending.len() > MAX_PENDING_BYTES {
            let overflow = self.pending.len() - MAX_PENDING_BYTES;
            if let Some(end) = control_string_end(&self.pending[overflow..]) {
                self.pending.drain(..overflow + end);
            } else if let Some(start) = self.pending[overflow..]
                .iter()
                .position(|byte| *byte == 0x1b)
            {
                self.pending.drain(..overflow + start);
            } else {
                self.pending.clear();
            }
        }
        let escape_ready_len = incomplete_escape_start(&self.pending).unwrap_or(self.pending.len());
        let ready_len =
            incomplete_utf8_start(&self.pending[..escape_ready_len]).unwrap_or(escape_ready_len);
        let ready = self.pending.drain(..ready_len).collect::<Vec<_>>();
        let mut replay = ReplayState {
            last_printed: &mut self.last_printed,
            wrap: &mut self.wrap,
            audible_bell: &mut self.audible_bell,
            focus_events: &mut self.focus_events,
            extended_keys: &mut self.extended_keys,
            query_replies: &mut self.query_replies,
            metadata: &mut self.metadata,
            effects,
        };
        replay_terminal_bytes(parser, &ready, &mut replay);
    }

    /// Return whether the most recent processed bytes contained a standalone
    /// BEL. BEL terminators consumed as part of OSC/DCS/etc. are not reported.
    pub(crate) fn take_audible_bell(&mut self) -> bool {
        std::mem::take(&mut self.audible_bell)
    }

    pub(crate) fn focus_events(&self) -> bool {
        self.focus_events
    }

    pub(crate) fn extended_keys(&self) -> bool {
        self.extended_keys
    }

    pub(crate) fn take_query_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.query_replies)
    }

    pub(crate) fn take_metadata(&mut self) -> TerminalMetadata {
        std::mem::take(&mut self.metadata)
    }

    pub(crate) fn reset_transient(&mut self) {
        self.pending.clear();
        self.last_printed = None;
        self.wrap = true;
        self.audible_bell = false;
    }

    #[cfg(test)]
    fn finish(&mut self, parser: &mut Parser) {
        let pending = std::mem::take(&mut self.pending);
        if !pending.is_empty() {
            parser.process(&pending);
        }
    }
}

/// Replay a retained PTY stream into a fresh parser using the same terminal
/// normalization as the live pane reader.
#[cfg(test)]
fn replay(parser: &mut Parser, bytes: &[u8]) {
    let mut state = OutputState::default();
    state.process(parser, bytes);
    state.finish(parser);
}

fn control_string_end(bytes: &[u8]) -> Option<usize> {
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == 0x07 {
            return Some(index + 1);
        }
        if bytes[index] == 0x1b && bytes.get(index + 1) == Some(&b'\\') {
            return Some(index + 2);
        }
        index += 1;
    }
    None
}

fn incomplete_escape_start(bytes: &[u8]) -> Option<usize> {
    let start = bytes.iter().rposition(|byte| *byte == 0x1b)?;
    if start + 1 == bytes.len()
        && let Some(previous) = bytes[..start].iter().rposition(|byte| *byte == 0x1b)
        && matches!(bytes.get(previous + 1), Some(b']' | b'P' | b'^' | b'_'))
        && escape_end(bytes, previous).is_none()
    {
        return Some(previous);
    }
    escape_end(bytes, start).is_none().then_some(start)
}

fn incomplete_utf8_start(bytes: &[u8]) -> Option<usize> {
    let error = std::str::from_utf8(bytes).err()?;
    error.error_len().is_none().then_some(error.valid_up_to())
}

pub(crate) fn escape_end(bytes: &[u8], start: usize) -> Option<usize> {
    let kind = *bytes.get(start + 1)?;
    match kind {
        b'[' => bytes
            .iter()
            .enumerate()
            .skip(start + 2)
            .find(|(_, byte)| (0x40..=0x7e).contains(*byte))
            .map(|(index, _)| index + 1),
        b']' | b'P' | b'^' | b'_' => {
            let mut index = start + 2;
            while index < bytes.len() {
                if bytes[index] == 0x07 {
                    return Some(index + 1);
                }
                if bytes[index] == 0x1b {
                    return bytes
                        .get(index + 1)
                        .is_some_and(|byte| *byte == b'\\')
                        .then_some(index + 2);
                }
                index += 1;
            }
            None
        }
        b'#' => bytes.get(start + 2).map(|_| start + 3),
        _ => Some((start + 2).min(bytes.len())),
    }
}

fn repeat_count(sequence: &[u8]) -> Option<usize> {
    // DEC REP is CSI Ps b.  In particular, ESC b is a different (two-byte)
    // escape sequence and must not be sliced as if it were CSI b.
    if sequence.len() < 3 || !sequence.starts_with(b"\x1b[") || sequence.last() != Some(&b'b') {
        return None;
    }

    let body = &sequence[2..sequence.len() - 1];
    Some(
        body.split(|byte| *byte == b';')
            .next()
            .and_then(|value| {
                if value.is_empty() {
                    Some(1)
                } else {
                    std::str::from_utf8(value).ok()?.parse::<usize>().ok()
                }
            })
            .unwrap_or(1),
    )
}

struct ReplayState<'a> {
    last_printed: &'a mut Option<Vec<u8>>,
    wrap: &'a mut bool,
    audible_bell: &'a mut bool,
    focus_events: &'a mut bool,
    extended_keys: &'a mut bool,
    query_replies: &'a mut Vec<u8>,
    metadata: &'a mut TerminalMetadata,
    effects: bool,
}

fn replay_terminal_bytes(parser: &mut Parser, bytes: &[u8], state: &mut ReplayState<'_>) {
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == 0x1b
            && let Some(end) = escape_end(bytes, index)
        {
            let sequence = &bytes[index..end];
            if state.effects {
                state.metadata.observe(sequence);
            }
            if sequence == b"\x1b[s" {
                parser.process(b"\x1b7");
            } else if sequence == b"\x1b[u" {
                parser.process(b"\x1b8");
            } else if sequence == b"\x1b[c" {
                if state.effects {
                    state.query_replies.extend_from_slice(b"\x1b[?1;2c");
                }
                parser.process(sequence);
            } else if sequence == b"\x1b[>c" {
                if state.effects {
                    state.query_replies.extend_from_slice(b"\x1b[>84;0;0c");
                }
                parser.process(sequence);
            } else if sequence.starts_with(b"\x1bP$q") && sequence.ends_with(b"\x1b\\") {
                if state.effects {
                    state.query_replies.extend_from_slice(b"\x1bP0$r\x1b\\");
                }
                parser.process(sequence);
            } else if sequence == b"\x1b#8" {
                parser.process(&screen_alignment(parser));
            } else if let Some(mode) = wrap_mode(sequence) {
                // vt100 intentionally leaves DECAWM to its caller.  It
                // still needs to see other private modes in a combined
                // sequence (for example ?7;25h), so process the escape
                // first and then update our local mode bit.
                parser.process(sequence);
                *state.wrap = mode;
            } else if sequence == b"\x1bc" {
                // RIS reconstructs vt100's Screen, including its mode
                // state. Keep the local DECAWM and REP state in lockstep.
                parser.process(sequence);
                *state.wrap = true;
                *state.last_printed = None;
            } else if let Some(count) = repeat_count(sequence) {
                if let Some(character) = state.last_printed.as_ref() {
                    let (_, column) = parser.screen().cursor_position();
                    let (_, columns) = parser.screen().size();
                    let limit = usize::from(columns.get().saturating_sub(column));
                    for _ in 0..count.min(limit) {
                        write_terminal_character(parser, character, *state.wrap);
                    }
                }
            } else if let Some(enabled) = focus_mode(sequence) {
                parser.process(sequence);
                *state.focus_events = enabled;
            } else if let Some(enabled) = extended_keys_mode(sequence) {
                parser.process(sequence);
                *state.extended_keys = enabled;
            } else {
                if sequence.len() <= MAX_CONTROL_SEQUENCE_BYTES
                    || sequence.get(1) == Some(&b']')
                {
                    parser.process(sequence);
                }
            }
            index = end;
            continue;
        }

        let Some(character) = bytes.get(index).copied() else {
            break;
        };
        if character.is_ascii() {
            if character >= b' ' && character != 0x7f {
                write_terminal_character(parser, &[character], *state.wrap);
                *state.last_printed = Some(vec![character]);
            } else {
                if state.effects && character == 0x07 {
                    *state.audible_bell = true;
                }
                parser.process(&[character]);
            }
            index += 1;
            continue;
        }
        let Some(value) = std::str::from_utf8(&bytes[index..]).ok() else {
            parser.process(&[character]);
            index += 1;
            continue;
        };
        let Some(character) = value.chars().next() else {
            break;
        };
        let length = character.len_utf8();
        write_terminal_character(parser, &bytes[index..index + length], *state.wrap);
        *state.last_printed = Some(bytes[index..index + length].to_vec());
        index += length;
    }
}

fn focus_mode(sequence: &[u8]) -> Option<bool> {
    match sequence {
        b"\x1b[?1004h" => Some(true),
        b"\x1b[?1004l" => Some(false),
        _ => None,
    }
}

fn extended_keys_mode(sequence: &[u8]) -> Option<bool> {
    let body = sequence.strip_prefix(b"\x1b[>4")?;
    let body = body.strip_suffix(b"m")?;
    if body.is_empty() {
        return Some(false);
    }
    let body = body.strip_prefix(b";")?;
    let level = std::str::from_utf8(body).ok()?.parse::<u32>().ok()?;
    Some(level > 0)
}

fn wrap_mode(sequence: &[u8]) -> Option<bool> {
    if sequence.len() < 5 || !sequence.starts_with(b"\x1b[?") {
        return None;
    }
    let mode = match sequence.last().copied() {
        Some(b'h') => true,
        Some(b'l') => false,
        _ => return None,
    };
    let mut includes_wrap = false;
    for value in sequence[3..sequence.len() - 1].split(|byte| *byte == b';') {
        let Ok(value) = std::str::from_utf8(value) else {
            return None;
        };
        let Ok(value) = value.parse::<u16>() else {
            return None;
        };
        includes_wrap |= value == 7;
    }
    includes_wrap.then_some(mode)
}

fn write_terminal_character(parser: &mut Parser, character: &[u8], wrap: bool) {
    let (row, col) = parser.screen().cursor_position();
    let cols = parser.screen().size().1;
    parser.process(character);
    if !wrap && col.saturating_add(1) >= cols.get() {
        restore_no_wrap_cursor(parser, row);
    }
}

fn restore_no_wrap_cursor(parser: &mut Parser, row: u16) {
    let (rows, cols) = parser.screen().size();
    if cols.get() == 0 || rows.get() == 0 {
        return;
    }
    let mut position = Vec::new();
    position.extend_from_slice(b"\x1b[");
    position.extend_from_slice((u32::from(row.min(rows.get().saturating_sub(1))) + 1).to_string().as_bytes());
    position.extend_from_slice(b";");
    position.extend_from_slice(u32::from(cols.get()).to_string().as_bytes());
    position.push(b'H');
    parser.process(&position);
}

fn screen_alignment(parser: &Parser) -> Vec<u8> {
    let (rows, cols) = parser.screen().size();
    let (cursor_row, cursor_col) = parser.screen().cursor_position();
    let mut output = Vec::new();
    output.extend_from_slice(b"\x1b[2J");
    for row in 0..rows.get() {
        output.extend_from_slice(b"\x1b[");
        output.extend_from_slice((u32::from(row) + 1).to_string().as_bytes());
        output.extend_from_slice(b";1H");
        output.extend(std::iter::repeat_n(b'E', usize::from(cols.get())));
    }
    output.extend_from_slice(b"\x1b[");
    output.extend_from_slice((u32::from(cursor_row) + 1).to_string().as_bytes());
    output.push(b';');
    output.extend_from_slice((u32::from(cursor_col) + 1).to_string().as_bytes());
    output.push(b'H');
    output
}

pub(crate) fn size() -> Size {
    let stdin = io::stdin();
    match tcgetwinsize(stdin.as_fd()) {
        Ok(winsize) if winsize.ws_col > 0 && winsize.ws_row > 0 => {
            Size::new(winsize.ws_col, winsize.ws_row)
        }
        _ => Size::new(80, 24),
    }
}


#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TerminalModes {
    pub alternate: bool,
    pub mouse: bool,
    pub focus: bool,
    pub paste: bool,
    pub extkeys: bool,
    pub application_cursor: bool,
    pub application_keypad: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Capabilities {
    pub alternate_enter: Option<&'static [u8]>,
    pub alternate_leave: Option<&'static [u8]>,
    pub mouse_enable: Option<&'static [u8]>,
    pub mouse_disable: Option<&'static [u8]>,
    pub paste_enable: Option<&'static [u8]>,
    pub paste_disable: Option<&'static [u8]>,
    pub focus_enable: Option<&'static [u8]>,
    pub focus_disable: Option<&'static [u8]>,
    pub sync_begin: Option<&'static [u8]>,
    pub sync_end: Option<&'static [u8]>,
    pub extkeys_enable: Option<&'static [u8]>,
    pub extkeys_disable: Option<&'static [u8]>,
    pub clipboard: bool,
}

const ALTERNATE_ENTER: &[u8] = b"\x1b[?1049h";
const ALTERNATE_LEAVE: &[u8] = b"\x1b[?1049l";
const MOUSE_ENABLE: &[u8] = b"\x1b[?1000h\x1b[?1002h\x1b[?1006h";
const MOUSE_DISABLE: &[u8] = b"\x1b[?1000l\x1b[?1002l\x1b[?1006l";
const PASTE_ENABLE: &[u8] = b"\x1b[?2004h";
const PASTE_DISABLE: &[u8] = b"\x1b[?2004l";
const FOCUS_ENABLE: &[u8] = b"\x1b[?1004h";
const FOCUS_DISABLE: &[u8] = b"\x1b[?1004l";
pub(crate) const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";
pub(crate) const SYNC_END: &[u8] = b"\x1b[?2026l";
const EXTKEYS_ENABLE: &[u8] = b"\x1b[>4;2m";
const EXTKEYS_DISABLE: &[u8] = b"\x1b[>4m";

impl Capabilities {
    pub(crate) fn for_term(term: &str, features: &str) -> Self {
        let mut capabilities = match term {
            "tmux-256color" | "xterm-ghostty" => Self {
                alternate_enter: Some(ALTERNATE_ENTER),
                alternate_leave: Some(ALTERNATE_LEAVE),
                mouse_enable: Some(MOUSE_ENABLE),
                mouse_disable: Some(MOUSE_DISABLE),
                paste_enable: Some(PASTE_ENABLE),
                paste_disable: Some(PASTE_DISABLE),
                focus_enable: Some(FOCUS_ENABLE),
                focus_disable: Some(FOCUS_DISABLE),
                sync_begin: Some(SYNC_BEGIN),
                sync_end: Some(SYNC_END),
                extkeys_enable: None,
                extkeys_disable: None,
                clipboard: true,
            },
            "xterm-256color" => Self {
                sync_begin: None,
                sync_end: None,
                ..Self::for_term("tmux-256color", "")
            },
            _ => Self {
                alternate_enter: Some(ALTERNATE_ENTER),
                alternate_leave: Some(ALTERNATE_LEAVE),
                mouse_enable: None,
                mouse_disable: None,
                paste_enable: None,
                paste_disable: None,
                focus_enable: None,
                focus_disable: None,
                sync_begin: None,
                sync_end: None,
                extkeys_enable: None,
                extkeys_disable: None,
                clipboard: false,
            },
        };
        for entry in features.split([',', ' ']).filter(|entry| !entry.is_empty()) {
            let mut parts = entry.split(':');
            let Some(pattern) = parts.next() else {
                continue;
            };
            if !wildcard_match(pattern, term) {
                continue;
            }
            for feature in parts {
                match feature.to_ascii_lowercase().as_str() {
                    "sync" => {
                        capabilities.sync_begin = Some(SYNC_BEGIN);
                        capabilities.sync_end = Some(SYNC_END);
                    }
                    "clipboard" => capabilities.clipboard = true,
                    "focus" => {
                        capabilities.focus_enable = Some(FOCUS_ENABLE);
                        capabilities.focus_disable = Some(FOCUS_DISABLE);
                    }
                    "bpaste" => {
                        capabilities.paste_enable = Some(PASTE_ENABLE);
                        capabilities.paste_disable = Some(PASTE_DISABLE);
                    }
                    "extkeys" => {
                        capabilities.extkeys_enable = Some(EXTKEYS_ENABLE);
                        capabilities.extkeys_disable = Some(EXTKEYS_DISABLE);
                    }
                    _ => {}
                }
            }
        }
        capabilities
    }

    pub(crate) fn observe_attach_modes(&mut self, mut bytes: &[u8]) {
        if let Some(rest) = bytes.strip_prefix(SYNC_BEGIN) {
            self.sync_end = Some(SYNC_END);
            bytes = rest;
        }
        // The attach encoder prefixes display bytes with mode transitions.
        // Stop at the first display byte rather than looking inside the frame.
        while let Some((sequence, rest)) = [
            ALTERNATE_ENTER, ALTERNATE_LEAVE, MOUSE_ENABLE, MOUSE_DISABLE,
            PASTE_ENABLE, PASTE_DISABLE, FOCUS_ENABLE, FOCUS_DISABLE,
            EXTKEYS_ENABLE, EXTKEYS_DISABLE,
        ].into_iter().find_map(|sequence| bytes.strip_prefix(sequence).map(|rest| (sequence, rest))) {
            match sequence {
                PASTE_ENABLE => self.paste_disable = Some(PASTE_DISABLE),
                FOCUS_ENABLE => self.focus_disable = Some(FOCUS_DISABLE),
                EXTKEYS_ENABLE => self.extkeys_disable = Some(EXTKEYS_DISABLE),
                _ => {}
            }
            bytes = rest;
        }
    }
}

fn wildcard_match(pattern: &str, value: &str) -> bool {
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let mut pattern_index = 0;
    let mut value_index = 0;
    let mut star = None;
    let mut star_value = 0;
    while value_index < value.len() {
        if pattern_index < pattern.len()
            && (pattern[pattern_index] == b'?' || pattern[pattern_index] == value[value_index])
        {
            pattern_index += 1;
            value_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
            star = Some(pattern_index);
            pattern_index += 1;
            star_value = value_index;
        } else if let Some(star_index) = star {
            pattern_index = star_index + 1;
            star_value += 1;
            value_index = star_value;
        } else {
            return false;
        }
    }
    while pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
        pattern_index += 1;
    }
    pattern_index == pattern.len()
}

pub(crate) fn mode_diff(
    previous: TerminalModes,
    desired: TerminalModes,
    capabilities: &Capabilities,
    output: &mut Vec<u8>,
) {
    if previous.alternate != desired.alternate {
        if desired.alternate {
            if let Some(bytes) = capabilities.alternate_enter {
                output.extend_from_slice(bytes);
            }
        } else if let Some(bytes) = capabilities.alternate_leave {
            output.extend_from_slice(bytes);
        }
    }
    if previous.mouse != desired.mouse {
        if desired.mouse {
            if let Some(bytes) = capabilities.mouse_enable {
                output.extend_from_slice(bytes);
            }
        } else if let Some(bytes) = capabilities.mouse_disable {
            output.extend_from_slice(bytes);
        }
    }
    if previous.paste != desired.paste {
        if desired.paste {
            if let Some(bytes) = capabilities.paste_enable {
                output.extend_from_slice(bytes);
            }
        } else if let Some(bytes) = capabilities.paste_disable {
            output.extend_from_slice(bytes);
        }
    }
    if previous.focus != desired.focus {
        if desired.focus {
            if let Some(bytes) = capabilities.focus_enable {
                output.extend_from_slice(bytes);
            }
        } else if let Some(bytes) = capabilities.focus_disable {
            output.extend_from_slice(bytes);
        }
    }
    if previous.extkeys != desired.extkeys {
        if desired.extkeys {
            if let Some(bytes) = capabilities.extkeys_enable {
                output.extend_from_slice(bytes);
            }
        } else if let Some(bytes) = capabilities.extkeys_disable {
            output.extend_from_slice(bytes);
        }
    }
    if previous.application_cursor != desired.application_cursor {
        output.extend_from_slice(if desired.application_cursor {
            b"\x1b[?1h"
        } else {
            b"\x1b[?1l"
        });
    }
    if previous.application_keypad != desired.application_keypad {
        output.extend_from_slice(if desired.application_keypad {
            b"\x1b="
        } else {
            b"\x1b>"
        });
    }
}

pub(crate) fn setup_sequence(capabilities: &Capabilities) -> Vec<u8> {
    let mut setup = Vec::new();
    mode_diff(
        TerminalModes::default(),
        TerminalModes {
            alternate: true,
            mouse: true,
            paste: true,
            focus: true,
            extkeys: true,
            application_cursor: false,
            application_keypad: false,
        },
        capabilities,
        &mut setup,
    );
    setup
}

pub(crate) fn restore_sequence(capabilities: &Capabilities) -> Vec<u8> {
    let mut restore = Vec::new();
    mode_diff(
        TerminalModes {
            alternate: true,
            mouse: true,
            paste: true,
            focus: true,
            extkeys: true,
            application_cursor: true,
            application_keypad: true,
        },
        TerminalModes::default(),
        capabilities,
        &mut restore,
    );
    if let Some(bytes) = capabilities.sync_end {
        restore.extend_from_slice(bytes);
    }
    restore.extend_from_slice(b"\x1b[?25h\x1b[0m");
    restore
}

pub(crate) struct RawTerminal {
    original: Termios,
    active: bool,
}

impl RawTerminal {
    pub(crate) fn enter() -> io::Result<Self> {
        let stdin = io::stdin();
        let original = tcgetattr(stdin.as_fd()).map_err(io::Error::from)?;
        let mut raw = original.clone();
        raw.make_raw();
        raw.special_codes[SpecialCodeIndex::VMIN] = 1;
        raw.special_codes[SpecialCodeIndex::VTIME] = 0;
        tcsetattr(stdin.as_fd(), OptionalActions::Now, &raw).map_err(io::Error::from)?;
        Ok(Self {
            original,
            active: true,
        })
    }

    pub(crate) fn original_termios(&self) -> Termios {
        self.original.clone()
    }

    pub(crate) fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        let stdin = io::stdin();
        let result =
            tcsetattr(stdin.as_fd(), OptionalActions::Now, &self.original).map_err(io::Error::from);
        self.active = false;
        result
    }
}

pub(crate) fn make_raw(original: &Termios) -> Termios {
    let mut raw = original.clone();
    raw.make_raw();
    raw.special_codes[SpecialCodeIndex::VMIN] = 1;
    raw.special_codes[SpecialCodeIndex::VTIME] = 0;
    raw
}

pub(crate) fn apply_termios(termios: &Termios) -> io::Result<()> {
    let stdin = io::stdin();
    tcsetattr(stdin.as_fd(), OptionalActions::Now, termios).map_err(io::Error::from)
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_line_burst_fits_with_full_scrollback() {
        use super::{PaneTerminal, Size, replica_output_scroll_bound};
        use crate::pane_stream::Event;

        let mut terminal = PaneTerminal::new(Size::new(120, 24), 10_000);
        terminal.feed_replica(&b"x\r\n".repeat(10_024));
        assert_eq!(terminal.parser.screen().scrollback_len(), 10_000);
        let lines = 2_700;
        let burst = b"x\r\n".repeat(lines);
        assert!(terminal.replica_mutation_peak(&Event::Output(burst.clone().into()), 63 * 1024 * 1024).is_some(),
            "a burst of short log lines must not exhaust the replica budget");
        assert_eq!(replica_output_scroll_bound(&[], &burst, 24, 120), lines + lines / 120 + 1);
    }

    #[test]
    fn sgr_heavy_replica_redraw_fits_budget() {
        use super::{PaneTerminal, Size};
        use crate::pane_stream::Event;

        let mut terminal = PaneTerminal::new(Size::new(120, 40), 10_000);
        terminal.feed_replica(b"history row with content\r\n".repeat(10_040).as_slice());
        let mut redraw = b"\x1b[H".to_vec();
        redraw.extend_from_slice(&b"\x1b[31mX\x1b[0m".repeat(1_600));
        let peak = terminal.replica_mutation_peak(&Event::Output(redraw.clone().into()), 32 * 1024 * 1024);
        assert!(peak.is_some(), "a color-only escape cannot grow the scrollback");
        terminal.feed_replica(&redraw);
        assert!(terminal.parser.screen().contents().starts_with("XXXX"));
    }

    #[test]
    fn replica_resize_charges_peak_before_mutation() {
        use super::{PaneTerminal, Size, TerminalControl};
        use crate::pane_stream::Event;

        let terminal = PaneTerminal::new(Size::new(40, 6), 10_000);
        let resize = |cols, rows| Event::Control(TerminalControl::Resize(Size::new(cols, rows)));
        let ceiling = 63 * 1024 * 1024;
        let small = resize(120, 40);
        let peak = terminal.replica_mutation_peak(&small, ceiling).unwrap();
        assert_eq!(terminal.replica_mutation_peak(&small, peak), Some(peak));
        assert_eq!(terminal.replica_mutation_peak(&small, peak - 1), None);
        let huge = resize(4000, 800);
        assert_eq!(terminal.replica_mutation_peak(&huge, ceiling), None);
        assert!(terminal.replica_mutation_peak(&huge, usize::MAX).unwrap() >= 4000 * 800 * 32);
        assert_eq!(terminal.parser.screen().size().0.get(), 6);
        assert_eq!(terminal.parser.screen().size().1.get(), 40);
    }

    use std::num::NonZeroU16;

    use super::*;

    #[test]
    fn clear_history_in_alternate_screen_clears_primary_scrollback() {
        let mut terminal = PaneTerminal::new(Size::new(16, 2), 16);
        terminal.feed(b"history\r\nprimary\r\nvisible");
        assert_eq!(terminal.parser.screen().scrollback_len(), 1);
        terminal.feed(b"\x1b[?1049hEditor");

        terminal.apply_control(TerminalControl::ClearHistory);

        assert!(terminal.parser.screen().alternate_screen());
        assert_eq!(terminal.parser.screen().contents(), "Editor");
        terminal.feed(b"\x1b[?1049l");
        assert_eq!(terminal.parser.screen().scrollback_len(), 0);
        assert_eq!(terminal.parser.screen().contents(), "primary\nvisible");
    }

    #[derive(Debug, Eq, PartialEq)]
    struct ScreenSnapshot {
        contents: Vec<u8>,
        cursor: (u16, u16),
        alternate: bool,
        scrollback: usize,
        fgcolor: vt100::Color,
        bgcolor: vt100::Color,
        bold: bool,
        dim: bool,
        italic: bool,
        underline: bool,
        inverse: bool,
        wrapped_rows: Vec<bool>,
    }

    fn snapshot(parser: &Parser) -> ScreenSnapshot {
        let screen = parser.screen();
        let (rows, _) = screen.size();
        ScreenSnapshot {
            contents: screen.contents_formatted().into_bytes(),
            cursor: screen.cursor_position(),
            alternate: screen.alternate_screen(),
            scrollback: screen.scrollback(),
            fgcolor: screen.fgcolor(),
            bgcolor: screen.bgcolor(),
            bold: screen.bold(),
            dim: screen.dim(),
            italic: screen.italic(),
            underline: screen.underline(),
            inverse: screen.inverse(),
            wrapped_rows: (0..rows.get()).map(|row| screen.row_wrapped(row)).collect(),
        }
    }

    /// Exercise all byte boundaries in addition to the live one-shot path.
    /// PTY reads can split an escape, UTF-8 scalar, OSC, or REP sequence at
    /// any position, so this is the deterministic oracle for OutputState.
    fn assert_chunk_invariant(bytes: &[u8], rows: u16, cols: u16) {
        let mut expected_parser = Parser::new(NonZeroU16::new(rows).unwrap(), NonZeroU16::new(cols).unwrap(), 100);
        let mut expected_state = OutputState::default();
        expected_state.process(&mut expected_parser, bytes);
        expected_state.finish(&mut expected_parser);
        let expected = snapshot(&expected_parser);

        for chunk_size in 1..=bytes.len().max(1) {
            let mut parser = Parser::new(NonZeroU16::new(rows).unwrap(), NonZeroU16::new(cols).unwrap(), 100);
            let mut state = OutputState::default();
            for chunk in bytes.chunks(chunk_size) {
                state.process(&mut parser, chunk);
            }
            state.finish(&mut parser);
            assert_eq!(snapshot(&parser), expected, "chunk size {chunk_size}");
        }

        let mut replay_parser = Parser::new(NonZeroU16::new(rows).unwrap(), NonZeroU16::new(cols).unwrap(), 100);
        replay(&mut replay_parser, bytes);
        assert_eq!(snapshot(&replay_parser), expected, "replay diverged");
    }

    #[test]
    fn output_state_clamps_dec_repeat_to_the_remaining_row() {
        let mut parser = Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(10).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"X\x1b[1000000b");
        assert_eq!(parser.screen().rows(0, 10).next(), Some("XXXXXXXXXX".to_owned()));
        assert_eq!(parser.screen().cursor_position(), (0, 10));
    }

    #[test]
    fn output_state_caps_an_incomplete_sequence() {
        let mut parser = Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(10).unwrap(), 100);
        let mut state = OutputState::default();
        let mut bytes = b"\x1b]52;c;".to_vec();
        bytes.resize(MAX_PENDING_BYTES * 2, b'A');
        state.process(&mut parser, &bytes);
        assert!(state.pending.len() <= MAX_PENDING_BYTES);
    }

    #[test]
    fn output_state_expands_split_dec_repeat_sequences() {
        let mut parser = Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(10).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"A\x1b[4");
        state.process(&mut parser, b"bB");
        assert!(parser.screen().contents().starts_with("AAAAAB"));
    }

    #[test]
    fn output_state_expands_split_screen_alignment_sequences() {
        let mut parser = Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(4).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"\x1b#");
        state.process(&mut parser, b"8");
        assert!(parser.screen().rows(0, 4).all(|row| row == "EEEE"));
    }

    #[test]
    fn output_state_honors_split_no_wrap_mode_sequences() {
        let mut parser = Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(5).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"\x1b[?7");
        state.process(&mut parser, b"labcdeF");
        assert_eq!(parser.screen().rows(0, 5).next(), Some("abcdF".to_owned()));
    }

    #[test]
    fn output_state_tracks_wrap_in_combined_private_mode_sequences() {
        let mut parser = Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(5).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"\x1b[?7;25labcdeF");
        assert_eq!(parser.screen().rows(0, 5).next(), Some("abcdF".to_owned()));
        assert!(parser.screen().hide_cursor());
    }

    #[test]
    fn output_state_honors_split_utf8_characters() {
        let mut parser = Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(10).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"\xe3");
        state.process(&mut parser, b"\x81\x82");
        assert!(parser.screen().contents().contains('あ'));
    }

    #[test]
    fn output_state_does_not_treat_esc_b_as_dec_repeat() {
        let mut parser = Parser::new(NonZeroU16::new(2).unwrap(), NonZeroU16::new(8).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"A\x1bbB");
        state.finish(&mut parser);
        assert_eq!(parser.screen().rows(0, 8).next(), Some("AB".to_owned()));
    }

    #[test]
    fn repeat_count_only_accepts_csi_repeat_sequences() {
        assert_eq!(repeat_count(b"\x1bb"), None);
        assert_eq!(repeat_count(b"\x1b[b"), Some(1));
        assert_eq!(repeat_count(b"\x1b[4b"), Some(4));
        assert_eq!(repeat_count(b"\x1b[4;2b"), Some(4));
    }

    #[test]
    fn output_state_ris_resets_local_wrap_and_repeat_state() {
        let mut parser = Parser::new(NonZeroU16::new(2).unwrap(), NonZeroU16::new(5).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"A\x1b[?7lbcde\x1bc\x1b[2bF");
        state.finish(&mut parser);

        // RIS clears the old screen, restores DECAWM, and clears the
        // preceding graphic character used by REP.
        assert_eq!(parser.screen().rows(0, 5).next(), Some("F".to_owned()));
        assert_eq!(parser.screen().cursor_position(), (0, 1));
    }

    #[test]
    fn output_state_preserves_wrap_mode_across_alternate_screen_switches() {
        let bytes = b"\x1b[?7labcde\x1b[?1049h12345F\x1b[?1049lZ";
        assert_chunk_invariant(bytes, 2, 5);

        let mut parser = Parser::new(NonZeroU16::new(2).unwrap(), NonZeroU16::new(5).unwrap(), 100);
        replay(&mut parser, bytes);
        assert!(!parser.screen().alternate_screen());
        assert_eq!(parser.screen().rows(0, 5).next(), Some("abcdZ".to_owned()));
    }

    #[test]
    fn output_state_is_chunk_invariant_for_vt100_fixture() {
        let bytes = b"\x1b[2J\x1b[1;1Hplain \x1b[31mred\x1b[0m \xc3\xa9\xe3\x81\x82\xcc\x81\r\n\x1b[2;3HAB\x1b[4bC\x1b[?25l\x1b]2;window title\x07\x1b]7;file:///tmp/demo\x1b\\\x1b[?25h";
        assert_chunk_invariant(bytes, 4, 20);
    }

    #[test]
    fn output_state_is_chunk_invariant_for_reset_alt_and_malformed_sequences() {
        let bytes = b"prefix\x1b[?7l012345\x1b[?1049hALT\x1b[?1049l\x1bcpost\x1b[31\x1b[?25h\x1b]2;unterminated";
        assert_chunk_invariant(bytes, 3, 6);
    }

    #[test]
    fn restore_sequence_disables_application_modes() {
        let restore = restore_sequence(&Capabilities::for_term("tmux-256color", ""));
        assert!(restore.windows(5).any(|window| window == b"\x1b[?1l"));
        assert!(restore.windows(2).any(|window| window == b"\x1b>"));
    }

    #[test]
    fn output_state_replies_to_pane_terminal_queries() {
        let mut parser = Parser::new(NonZeroU16::new(2).unwrap(), NonZeroU16::new(20).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"\x1b[c\x1b[>c\x1bP$qm\x1b\\");
        assert_eq!(
            state.take_query_replies(),
            b"\x1b[?1;2c\x1b[>84;0;0c\x1bP0$r\x1b\\".to_vec()
        );
    }

    #[test]
    fn output_state_tracks_focus_and_extended_key_requests() {
        let mut parser = Parser::new(NonZeroU16::new(2).unwrap(), NonZeroU16::new(20).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"\x1b[?1004h\x1b[>4;2m");
        assert!(state.focus_events());
        assert!(state.extended_keys());
        state.process(&mut parser, b"\x1b[?1004l\x1b[>4m");
        assert!(!state.focus_events());
        assert!(!state.extended_keys());
    }

    #[test]
    fn output_state_reports_only_standalone_audible_bells() {
        let mut parser = Parser::new(NonZeroU16::new(2).unwrap(), NonZeroU16::new(20).unwrap(), 100);
        let mut state = OutputState::default();
        state.process(&mut parser, b"\x1b]2;title\x07");
        assert!(!state.take_audible_bell());

        state.process(&mut parser, b"\x1b]7;file:///tmp\x1b");
        assert!(!state.take_audible_bell());
        state.process(&mut parser, b"\\\x07");
        assert!(state.take_audible_bell());
    }
}
