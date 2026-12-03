use std::collections::VecDeque;
use std::io;
use std::sync::Arc;

use crate::model::Size;
use crate::terminal;

mod surface;
#[cfg(test)]
mod oracle;
pub(super) use surface::SurfaceInput;
use surface::ComposedFrame;

use super::{
    AttachedClient, AttachedPrompt, CellStyle, HashMap, Session, Window,
    append_cell_style, copy_mode_line_number_width_from_mode, display_prompt_input,
    format_display_width, pane_content_rect, parse_on_off, render_buffer_mode_overlay,
    render_client_mode_overlay, render_copy_mode_position, render_layout_separators,
    render_pane_scrollbar, render_panes_mode_overlay, render_status_line, render_tree_mode_overlay,
};

pub(super) struct DisplaySnapshot<'a> {
    pub(super) session: &'a Session,
    pub(super) window: &'a Window,
    pub(super) client: Option<&'a AttachedClient>,
    pub(super) options: &'a HashMap<String, String>,
    pub(super) message: Option<&'a str>,
    pub(super) history_limit: usize,
    pub(super) modes: Option<DisplayModes>,
    pub(super) forced_sync_revision: u64,
}

pub(super) struct DisplayModes {
    pub(super) previous: terminal::TerminalModes,
    pub(super) desired: terminal::TerminalModes,
    pub(super) capabilities: terminal::Capabilities,
}

#[cfg(test)]
pub(super) struct DisplayFrame {
    pub(super) bytes: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DisplayCursor {
    Hidden,
    Visible { row: u16, col: u16 },
}

impl DisplayCursor {
    fn visible(self) -> bool {
        matches!(self, Self::Visible { .. })
    }

    fn clamp(self, size: Size) -> Self {
        match self {
            Self::Visible { row, col } => Self::Visible {
                row: row.clamp(1, size.rows()),
                col: col.clamp(1, size.cols()),
            },
            Self::Hidden => Self::Hidden,
        }
    }

    fn write(self, output: &mut Vec<u8>) {
        if let Self::Visible { row, col } = self {
            output.extend_from_slice(format!("\x1b[{row};{col}H\x1b[?25h").as_bytes());
        }
    }
}

fn prompt_column(width: u16, prompt: &str) -> u16 {
    let column = format_display_width(prompt).min(usize::from(width.max(1)) - 1);
    u16::try_from(column).unwrap_or(u16::MAX) + 1
}

fn pane_row(
    screen: &vt100::Screen,
    row: u16,
    cols: usize,
) -> impl Iterator<Item = (usize, Option<&vt100::Cell>, Option<&Arc<String>>)> {
    let cells = screen.row_cells(row).unwrap_or_default();
    let mut links = screen.row_hyperlinks(row).iter().peekable();
    (0..cols).map(move |col| {
        let cell = cells.get(col).filter(|cell| !cell.is_wide() || col + 1 < cols);
        let link = links.next_if(|(index, _)| usize::from(*index) == col).map(|(_, link)| link);
        (col, cell, link)
    })
}

impl DisplaySnapshot<'_> {
    #[cfg(test)]
    pub(super) fn assert_direct_equivalence(self, size: Size) {
        use std::num::NonZeroU16;

        let mut oracle = vt100::Parser::new(
            NonZeroU16::new(size.rows()).unwrap(),
            NonZeroU16::new(size.cols()).unwrap(),
            0,
        );
        oracle.process(&self.compose(true, None).bytes);
        let mut encoder = AttachEncoder::default();
        let mut direct = vt100::Parser::new(
            NonZeroU16::new(size.rows()).unwrap(),
            NonZeroU16::new(size.cols()).unwrap(),
            0,
        );
        encoder.deliver(encoder.encode(self.record(None), size, false), size, |bytes| {
            direct.process(bytes);
            Ok(())
        }).unwrap();
        for row in 0..size.rows() {
            for col in 0..size.cols() {
                let expected = oracle.screen().cell(row, col).unwrap();
                let actual = direct.screen().cell(row, col).unwrap();
                assert_eq!(actual.contents().trim_end_matches(' '), expected.contents().trim_end_matches(' '), "cell {row},{col}");
                assert_eq!(actual.is_wide(), expected.is_wide(), "cell {row},{col}");
                assert_eq!(actual.is_wide_continuation(), expected.is_wide_continuation(), "cell {row},{col}");
                if !actual.is_wide_continuation() {
                    assert_eq!(CellStyle::from_cell(actual), CellStyle::from_cell(expected), "cell {row},{col}");
                }
            }
        }
        assert_eq!(direct.screen().hide_cursor(), oracle.screen().hide_cursor());
        if !oracle.screen().hide_cursor() {
            assert_eq!(direct.screen().cursor_position(), oracle.screen().cursor_position());
        }
    }

    pub(super) fn record(self, effect: Option<Effect>) -> PendingFrame {
        let mut input = SurfaceInput::default();
        let cursor = self.draw(&mut input);
        PendingFrame {
            input, cursor, modes: self.modes, effect, forced_sync_revision: self.forced_sync_revision,
        }
    }

    fn draw(&self, output: &mut SurfaceInput) -> DisplayCursor {
        let Self { session, window, client, options, message, history_limit, .. } = *self;
        let active = window.active();
        let copy = client.and(active.and_then(|pane| pane.copy_mode.as_ref()));
        let prompt = client.and_then(|client| client.prompt.as_ref());
        let pane_prompt = prompt.filter(|prompt| prompt.pane);
        let status_prompt = prompt.filter(|prompt| !prompt.pane);
        let prompt_text = |prompt: &AttachedPrompt| {
            format!("{}{}", prompt.label, display_prompt_input(&prompt.input))
        };
        let pane_prompt_message = pane_prompt.map(prompt_text);
        let status_prompt_message = status_prompt
            .map(prompt_text)
            .or_else(|| copy.and_then(|mode| mode.prompt_display()));
        let status_prompt_cursor = (message.is_none()
            && !options.get("status").is_some_and(|value| !parse_on_off(value).unwrap_or(true)))
            .then(|| {
                status_prompt
                    .map(AttachedPrompt::cursor_display)
                    .or_else(|| copy.and_then(|mode| mode.prompt_cursor_display()))
            })
            .flatten();
        let mut cursor = DisplayCursor::Hidden;
        for pane in &window.panes {
            let content_rect =
                pane_content_rect(pane, &window.options, options, history_limit);
            if let Some(mode) = &pane.copy_mode {
                let parser = pane.copy_source.as_ref().map_or(&pane.terminal.parser, |source| {
                    &source.parser.as_ref().expect("prepared copy source").parser
                });
                let (cursor_row, cursor_col) = mode.cursor_viewport(parser);
                let hide_position = mode.hide_position;
                let viewport_start = mode.viewport_start(parser);
                let line_number_width = if mode.line_numbers {
                    copy_mode_line_number_width_from_mode(mode, parser)
                } else {
                    0
                };
                if pane.id == window.active_pane && !hide_position && !pane.dead {
                    cursor = DisplayCursor::Visible {
                        row: content_rect.y + u16::try_from(cursor_row).unwrap_or(u16::MAX) + 1,
                        col: content_rect.x + u16::try_from(cursor_col.saturating_add(line_number_width))
                            .unwrap_or(u16::MAX) + 1,
                    };
                }
                let screen = parser.screen();
                for row in 0..content_rect.rows {
                    output.position(content_rect.y + row + 1, content_rect.x + 1);
                    let logical_row = viewport_start + usize::from(row);
                    if line_number_width > 0 {
                        output.style(CellStyle { dim: true, ..CellStyle::default() });
                        output.text(&format!(
                            "{:>width$} ",
                            mode.line_number_value(logical_row),
                            width = line_number_width.saturating_sub(1)
                        ));
                    }
                    let content_cols =
                        usize::from(content_rect.cols).saturating_sub(line_number_width);
                    let cursor_on_row = !hide_position && cursor_row == usize::from(row);
                    let mut char_col = 0;
                    output.pane_cells(pane_row(screen, row, content_cols).map(|(col, cell, link)| {
                        let inverse = mode.cell_selected(logical_row, char_col)
                            || (cursor_on_row && cursor_col == col);
                        if !cell.is_some_and(vt100::Cell::is_wide_continuation) {
                            char_col += cell.map_or(1, |cell| {
                                let text = cell.contents();
                                if text.is_ascii() { 1 } else { text.chars().count() }
                            });
                        }
                        (cell, inverse, link)
                    }));
                    output.style(CellStyle::default());
                    output.erase_line();
                }
                let position_format = window
                    .options
                    .get("copy-mode-position-format")
                    .or_else(|| options.get("copy-mode-position-format"))
                    .map(String::as_str)
                    .unwrap_or("#[align=right][#{copy_position}/#{copy_position_limit}]");
                render_copy_mode_position(
                    output,
                    content_rect,
                    mode,
                    parser,
                    position_format,
                    options,
                );
                output.style(CellStyle::default());
            } else {
                let screen = pane.terminal.parser.screen();
                if pane.id == window.active_pane && !screen.hide_cursor() && !pane.dead {
                    let (row, col) = screen.cursor_position();
                    cursor = DisplayCursor::Visible {
                        row: content_rect.y + row.min(content_rect.rows.saturating_sub(1)) + 1,
                        col: content_rect.x + col.min(content_rect.cols.saturating_sub(1)) + 1,
                    };
                }
                for row in 0..content_rect.rows {
                    output.position(content_rect.y + row + 1, content_rect.x + 1);
                    output.pane_cells(pane_row(screen, row, usize::from(content_rect.cols))
                        .map(|(_, cell, link)| (cell, false, link)));
                    output.style(CellStyle::default());
                    output.erase_line();
                }
            }
            render_pane_scrollbar(
                output,
                pane,
                &window.options,
                options,
                history_limit,
            );
        }
        output.chrome();
        render_layout_separators(output, window);
        if let Some(message) = pane_prompt_message
            && let Some(active) = window
                .panes
                .iter()
                .find(|pane| pane.id == window.active_pane)
        {
            output.position(active.rect.y.saturating_add(active.rect.rows), active.rect.x + 1);
            output.erase_line();
            output.text(&message);
        }
        render_status_line(
            output,
            session,
            window,
            client.is_some_and(|client| client.prefix_pending),
            options,
            message,
            status_prompt_message.as_deref(),
        );
        if let Some(prompt) = status_prompt_cursor.as_deref() {
            let top = options.get("status-position").is_some_and(|value| value == "top");
            cursor = DisplayCursor::Visible {
                row: if top { 1 } else { session.size.rows().max(1) },
                col: prompt_column(session.size.cols(), prompt),
            };
        } else if let Some(prompt) = pane_prompt
            && let Some(active) = active
        {
            cursor = DisplayCursor::Visible {
                row: active.rect.y.saturating_add(active.rect.rows),
                col: active.rect.x + prompt_column(active.rect.cols, &prompt.cursor_display()),
            };
        }
        if let Some(tree_mode) = client.and_then(|client| client.tree_mode.as_ref()) {
            render_tree_mode_overlay(output, tree_mode, session.size);
            cursor = DisplayCursor::Hidden;
        } else if let Some(buffer_mode) = client.and_then(|client| client.buffer_mode.as_ref()) {
            render_buffer_mode_overlay(output, buffer_mode, session.size);
            cursor = DisplayCursor::Hidden;
        } else if let Some(client_mode) = client.and_then(|client| client.client_mode.as_ref()) {
            render_client_mode_overlay(output, client_mode, session.size);
            cursor = DisplayCursor::Hidden;
        } else if let Some(panes_mode) = client.and_then(|client| client.panes_mode.as_ref()) {
            render_panes_mode_overlay(output, panes_mode, session.size);
            cursor = DisplayCursor::Hidden;
        }
        cursor
    }
}

#[derive(Default)]
pub(super) struct AttachEncoder {
    size: Option<Size>,
    previous: Option<ComposedFrame>,
    forced_sync_revision: u64,
}

pub(super) struct PendingFrame {
    input: SurfaceInput,
    cursor: DisplayCursor,
    modes: Option<DisplayModes>,
    effect: Option<Effect>,
    forced_sync_revision: u64,
}

pub(super) struct AttachFrame {
    surface: ComposedFrame,
    bytes: Vec<u8>,
    pub(super) modes: Option<terminal::TerminalModes>,
    forced_sync_revision: u64,
}

const MAX_EFFECT_RECORDS: usize = 256;
const MAX_EFFECT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone)]
pub(super) enum Effect {
    Clipboard(Arc<[u8]>),
    Bell,
}

impl Effect {
    pub(super) fn bytes(&self) -> &[u8] {
        match self {
            Self::Clipboard(bytes) => bytes,
            Self::Bell => b"\x07",
        }
    }
}

pub(super) struct EffectRecord {
    pub(super) id: u64,
    revision: u64,
    pub(super) effect: Effect,
}

#[derive(Default)]
pub(super) struct Effects {
    queue: VecDeque<EffectRecord>,
    bytes: usize,
    next_id: u64,
    in_flight: Option<u64>,
    pub(super) overflowed: bool,
}

impl Effects {
    pub(super) fn enqueue(&mut self, effect: Effect, revision: u64) {
        if self.overflowed {
            return;
        }
        if matches!(effect, Effect::Bell)
            && self.queue.back().is_some_and(|record| {
                Some(record.id) != self.in_flight && matches!(record.effect, Effect::Bell)
            })
        {
            return;
        }
        let bytes = effect.bytes().len();
        // Reserve a copy of the effect in the in-flight ANSI frame. The
        // protocol writer borrows that frame rather than allocating more.
        if self.queue.len() == MAX_EFFECT_RECORDS
            || self.bytes.saturating_add(bytes).saturating_mul(2) > MAX_EFFECT_BYTES
            || bytes > crate::protocol::MAX_RENDER_BYTES
        {
            self.overflowed = true;
            return;
        }
        self.queue.push_back(EffectRecord { id: self.next_id, revision, effect });
        self.next_id = self.next_id.wrapping_add(1);
        self.bytes += bytes;
    }

    pub(super) fn front(&self, revision: u64) -> Option<&EffectRecord> {
        self.queue.front().filter(|record| revision.wrapping_sub(record.revision) <= u64::MAX / 2)
    }

    pub(super) fn begin_delivery(&mut self, id: u64) {
        debug_assert_eq!(self.queue.front().map(|record| record.id), Some(id));
        debug_assert!(self.in_flight.is_none());
        self.in_flight = Some(id);
    }

    pub(super) fn delivered(&mut self, id: u64) {
        assert_eq!(self.in_flight.take(), Some(id));
        let record = self.queue.pop_front().expect("in-flight effect");
        assert_eq!(record.id, id, "effect delivery order");
        self.bytes -= record.effect.bytes().len();
    }
}

impl AttachEncoder {
    pub(super) fn needs_clear(&self, size: Size, redraw: bool) -> bool {
        redraw || self.size != Some(size)
    }

    pub(super) fn encode(&self, frame: PendingFrame, size: Size, redraw: bool) -> AttachFrame {
        let PendingFrame { input, cursor, modes, effect, forced_sync_revision } = frame;
        let surface = input.compose(size, cursor);
        let clear = self.needs_clear(size, redraw);
        let previous = if clear { None } else { self.previous.as_ref() };
        let mut bytes = Vec::new();
        if let Some(modes) = &modes {
            terminal::mode_diff(modes.previous, modes.desired, &modes.capabilities, &mut bytes);
        }
        let sync = clear
            || !bytes.is_empty()
            || effect.is_some()
            || self.forced_sync_revision != forced_sync_revision
            || previous.is_some_and(|previous| !previous.same_chrome(&surface));
        if clear {
            bytes.extend_from_slice(b"\x1b[?25l\x1b[2J\x1b[H\x1b[0m");
        }
        if let Some(effect) = effect {
            bytes.extend_from_slice(effect.bytes());
        }
        surface.encode(previous, &mut bytes);
        if sync && !bytes.is_empty()
            && let Some(modes) = &modes
            && let (Some(begin), Some(end)) = (modes.capabilities.sync_begin, modes.capabilities.sync_end)
        {
            bytes.splice(..0, begin.iter().copied());
            bytes.extend_from_slice(end);
        }
        AttachFrame {
            surface,
            bytes,
            modes: modes.map(|modes| modes.desired),
            forced_sync_revision,
        }
    }

    pub(super) fn deliver(
        &mut self,
        frame: AttachFrame,
        size: Size,
        write: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        if !frame.bytes.is_empty()
            && let Err(error) = write(&frame.bytes)
        {
            *self = Self::default();
            return Err(error);
        }
        self.previous = Some(frame.surface);
        self.forced_sync_revision = frame.forced_sync_revision;
        self.size = Some(size);
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn render_screen_delta(
    previous: &vt100::Screen,
    current: &vt100::Screen,
) -> Result<Option<Vec<u8>>, ()> {
    if previous.size() != current.size()
        || previous.alternate_screen() != current.alternate_screen()
        || previous.application_cursor() != current.application_cursor()
        || previous.application_keypad() != current.application_keypad()
        || previous.bracketed_paste() != current.bracketed_paste()
        || previous.mouse_protocol_mode() != current.mouse_protocol_mode()
        || previous.mouse_protocol_encoding() != current.mouse_protocol_encoding()
    {
        return Err(());
    }
    let (rows, cols) = current.size();
    let changed_rows = (0..rows.get())
        .filter(|row| (0..cols.get()).any(|col| previous.cell(*row, col) != current.cell(*row, col)))
        .collect::<Vec<_>>();
    let changed = !changed_rows.is_empty();
    let cursor_changed = previous.cursor_position() != current.cursor_position()
        || previous.hide_cursor() != current.hide_cursor();
    let mut output = Vec::new();
    // Match tmux's redraw discipline: suppress a visible cursor before any
    // changed rows are written, then restore the final cursor state once.
    // When the cursor was already hidden, avoid emitting an idempotent hide.
    if changed && !previous.hide_cursor() {
        output.extend_from_slice(b"\x1b[?25l");
    }
    for row in changed_rows {
        output.extend_from_slice(format!("\x1b[{};1H", row.saturating_add(1)).as_bytes());
        let mut cell_style = CellStyle::default();
        for col in 0..cols.get() {
            let Some(cell) = current.cell(row, col) else {
                output.push(b' ');
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            append_cell_style(&mut output, &mut cell_style, CellStyle::from_cell(cell));
            if cell.contents().is_empty() {
                output.push(b' ');
            } else {
                output.extend_from_slice(cell.contents().as_bytes());
            }
        }
        output.extend_from_slice(b"\x1b[0m\x1b[K");
    }
    if changed && !current.hide_cursor() {
        let (row, col) = current.cursor_position();
        output.extend_from_slice(
            format!(
                "\x1b[{};{}H\x1b[?25h",
                row.saturating_add(1),
                col.saturating_add(1)
            )
            .as_bytes(),
        );
    } else if !changed && cursor_changed {
        if current.hide_cursor() {
            if !previous.hide_cursor() {
                output.extend_from_slice(b"\x1b[?25l");
            }
        } else {
            let (row, col) = current.cursor_position();
            output.extend_from_slice(
                format!("\x1b[{};{}H", row.saturating_add(1), col.saturating_add(1))
                    .as_bytes(),
            );
            if previous.hide_cursor() {
                output.extend_from_slice(b"\x1b[?25h");
            }
        }
    }
    Ok((!output.is_empty()).then_some(output))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn effects_are_ordered_and_bound_pending_and_in_flight_records() {
        let mut effects = Effects::default();
        effects.enqueue(Effect::Bell, 7);
        effects.enqueue(Effect::Bell, 7);
        assert!(effects.front(6).is_none());
        let first = effects.front(7).expect("bell").id;
        effects.begin_delivery(first);
        effects.enqueue(Effect::Bell, 7);
        effects.enqueue(Effect::Clipboard(Arc::from(&b"clip"[..])), 8);
        assert_eq!(effects.front(8).expect("in-flight bell").id, first);
        effects.delivered(first);
        let second = effects.front(8).expect("another bell").id;
        assert_ne!(second, first);
        effects.begin_delivery(second);
        effects.delivered(second);
        let clip = effects.front(8).expect("clipboard");
        assert_eq!(clip.effect.bytes(), b"clip");
        effects.begin_delivery(clip.id);
        for _ in 1..256 {
            effects.enqueue(Effect::Clipboard(Arc::from(&b"clip"[..])), 8);
        }
        assert!(!effects.overflowed);
        effects.enqueue(Effect::Clipboard(Arc::from(&b"clip"[..])), 8);
        assert!(effects.overflowed);
        assert_eq!(effects.queue.len(), 256);
    }

    #[test]
    fn identical_effect_frames_are_written_and_a_partial_write_discards_the_baseline() {
        struct PartialWriter(u8);

        impl Write for PartialWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0 += 1;
                match self.0 {
                    1 => Err(io::ErrorKind::Interrupted.into()),
                    2 => Ok(bytes.len().min(3)),
                    _ => Err(io::ErrorKind::BrokenPipe.into()),
                }
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let size = Size::new(12, 5);
        let mut encoder = AttachEncoder::default();
        let mut observed = Vec::new();
        let bell = |encoder: &AttachEncoder| encoder.encode(PendingFrame {
            input: SurfaceInput::default(),
            cursor: DisplayCursor::Hidden,
            modes: None,
            effect: Some(Effect::Bell),
            forced_sync_revision: 0,
        }, size, false);
        for _ in 0..2 {
            encoder.deliver(bell(&encoder), size, |bytes| {
                observed.extend(bytes.iter().copied().filter(|byte| *byte == 7));
                Ok(())
            }).expect("deliver bell");
        }
        assert_eq!(observed, b"\x07\x07");
        let mut writer = PartialWriter(0);
        let error = encoder.deliver(bell(&encoder), size, |bytes| {
            crate::protocol::write_render(&mut writer, bytes)
        }).expect_err("partial frame is not delivered");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(writer.0, 3, "resume writing after interrupt and short write");
        assert!(encoder.needs_clear(size, false));
    }
}
