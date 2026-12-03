use std::collections::VecDeque;
use std::io;
use std::num::NonZeroU16;
use std::sync::Arc;

use crate::model::Size;
use crate::terminal;

use super::{
    AttachedClient, AttachedPrompt, CellStyle, HashMap, Pane, Parser, Session, Window,
    append_cell_style, copy_mode_line_number_width_from_mode, display_prompt_input,
    format_display_width, pane_content_rect, parse_on_off, render_buffer_mode_overlay,
    render_client_mode_overlay, render_copy_mode_position, render_layout_separators,
    render_pane_scrollbar, render_panes_mode_overlay, render_status_line, render_tree_mode_overlay,
    replayed_copy_source_parser,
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

#[derive(PartialEq, Eq)]
struct DisplayChrome {
    forced_sync_revision: u64,
    status: Vec<u8>,
    layout: Vec<u8>,
    overlays: Vec<u8>,
}

pub(super) struct DisplayFrame {
    pub(super) bytes: Vec<u8>,
    chrome: DisplayChrome,
    pub(super) modes: Option<terminal::TerminalModes>,
    must_deliver: bool,
}

enum DisplayCursor {
    Hidden,
    Visible { row: u16, col: u16 },
}

impl DisplayCursor {
    fn write(self, output: &mut Vec<u8>) {
        if let Self::Visible { row, col } = self {
            output.extend_from_slice(format!("\x1b[{row};{col}H\x1b[?25h").as_bytes());
        }
    }
}

fn uncached_copy_source(pane: &Pane, history_limit: usize) -> Option<Parser> {
    let source = pane.copy_source.as_ref()?;
    let is_current = source.parser.as_ref().is_some_and(|cached| {
        cached.rows == pane.rect.rows.max(1)
            && cached.cols == pane.rect.cols.max(1)
            && cached.history_limit == history_limit
            && cached.parser.screen().scrollback() == 0
    });
    if is_current {
        None
    } else {
        replayed_copy_source_parser(pane, history_limit)
    }
}

fn display_copy_parser<'a>(pane: &'a Pane, fallback: Option<&'a Parser>) -> &'a Parser {
    fallback
        .or_else(|| pane.copy_source.as_ref()?.parser.as_ref().map(|cached| &cached.parser))
        .unwrap_or(&pane.parser)
}

fn prompt_column(width: u16, prompt: &str) -> u16 {
    let column = format_display_width(prompt).min(usize::from(width.max(1)) - 1);
    u16::try_from(column).unwrap_or(u16::MAX) + 1
}

impl DisplaySnapshot<'_> {
    pub(super) fn compose(&self, clear: bool, effect: Option<&[u8]>) -> DisplayFrame {
        let Self { session, window, client, options, message, history_limit, .. } = *self;
        let mut status_output = Vec::new();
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
        render_status_line(
            &mut status_output,
            session,
            window,
            client.is_some_and(|client| client.prefix_pending),
            options,
            message,
            status_prompt_message.as_deref(),
        );
        let mut output = Vec::new();
        let mut must_deliver = effect.is_some();
        if let Some(modes) = &self.modes {
            if let Some(begin) = modes.capabilities.sync_begin {
                output.extend_from_slice(begin);
            }
            let start = output.len();
            terminal::mode_diff(modes.previous, modes.desired, &modes.capabilities, &mut output);
            must_deliver |= start != output.len();
        }
        if clear {
            output.extend_from_slice(b"\x1b[?25l\x1b[2J\x1b[H\x1b[0m");
        } else {
            output.extend_from_slice(b"\x1b[?25l\x1b[H\x1b[0m");
        }
        if let Some(effect) = effect {
            output.extend_from_slice(effect);
        }
        let mut cursor = DisplayCursor::Hidden;
        for pane in &window.panes {
            let content_rect =
                pane_content_rect(pane, &window.options, options, history_limit);
            if let Some(mode) = &pane.copy_mode {
                let fallback = uncached_copy_source(pane, history_limit);
                let parser = display_copy_parser(pane, fallback.as_ref());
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
                let lines = screen.rows(0, content_rect.cols).collect::<Vec<_>>();
                let styles = (0..content_rect.rows)
                    .map(|row| {
                        (0..content_rect.cols)
                            .map(|col| {
                                screen
                                    .cell(row, col)
                                    .map(CellStyle::from_cell)
                                    .unwrap_or_default()
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
                let style_at = |row: u16, col: usize| {
                    styles
                        .get(usize::from(row))
                        .and_then(|row| row.get(col))
                        .copied()
                        .unwrap_or_default()
                };
                let mut cell_style = CellStyle::default();
                for row in 0..content_rect.rows {
                    output.extend_from_slice(
                        format!("\x1b[{};{}H", content_rect.y + row + 1, content_rect.x + 1)
                            .as_bytes(),
                    );
                    let line = lines
                        .get(usize::from(row))
                        .map(String::as_str)
                        .unwrap_or("");
                    let logical_row = viewport_start + usize::from(row);
                    if line_number_width > 0 {
                        output.extend_from_slice(b"\x1b[2m");
                        output.extend_from_slice(
                            format!(
                                "{:>width$} ",
                                mode.line_number_value(logical_row),
                                width = line_number_width.saturating_sub(1)
                            )
                            .as_bytes(),
                        );
                        output.extend_from_slice(b"\x1b[0m");
                    }
                    let content_cols =
                        usize::from(content_rect.cols).saturating_sub(line_number_width);
                    let mut display_col = 0usize;
                    for (char_col, character) in line.chars().enumerate() {
                        if display_col >= content_cols {
                            break;
                        }
                        let style = style_at(row, char_col);
                        append_cell_style(&mut output, &mut cell_style, style);
                        let selected = mode.cell_selected(logical_row, char_col);
                        let cursor = !hide_position
                            && cursor_row == usize::from(row)
                            && cursor_col == display_col;
                        if selected || cursor {
                            output.extend_from_slice(b"\x1b[7m");
                        }
                        let mut encoded = [0u8; 4];
                        output.extend_from_slice(character.encode_utf8(&mut encoded).as_bytes());
                        if selected || cursor {
                            output.extend_from_slice(b"\x1b[27m");
                            if style.inverse {
                                output.extend_from_slice(b"\x1b[7m");
                            }
                        }
                        display_col += if crate::cells::is_wide(character) {
                            2
                        } else {
                            1
                        };
                    }
                    while display_col < content_cols {
                        let style = style_at(row, display_col);
                        append_cell_style(&mut output, &mut cell_style, style);
                        let selected = mode.cell_selected(logical_row, display_col);
                        let cursor = !hide_position
                            && cursor_row == usize::from(row)
                            && cursor_col == display_col;
                        if selected || cursor {
                            output.extend_from_slice(b"\x1b[7m");
                        }
                        output.push(b' ');
                        if selected || cursor {
                            output.extend_from_slice(b"\x1b[27m");
                            if style.inverse {
                                output.extend_from_slice(b"\x1b[7m");
                            }
                        }
                        display_col += 1;
                    }
                    output.extend_from_slice(b"\x1b[0m\x1b[K");
                    cell_style = CellStyle::default();
                }
                let position_format = window
                    .options
                    .get("copy-mode-position-format")
                    .or_else(|| options.get("copy-mode-position-format"))
                    .map(String::as_str)
                    .unwrap_or("#[align=right][#{copy_position}/#{copy_position_limit}]");
                render_copy_mode_position(
                    &mut output,
                    content_rect,
                    mode,
                    parser,
                    position_format,
                    options,
                );
            } else {
                let screen = pane.parser.screen();
                if pane.id == window.active_pane && !screen.hide_cursor() && !pane.dead {
                    let (row, col) = screen.cursor_position();
                    cursor = DisplayCursor::Visible {
                        row: content_rect.y + row.min(content_rect.rows.saturating_sub(1)) + 1,
                        col: content_rect.x + col.min(content_rect.cols.saturating_sub(1)) + 1,
                    };
                }
                let mut cell_style = CellStyle::default();
                for row in 0..content_rect.rows {
                    output.extend_from_slice(
                        format!("\x1b[{};{}H", content_rect.y + row + 1, content_rect.x + 1)
                            .as_bytes(),
                    );
                    for col in 0..content_rect.cols {
                        if let Some(cell) = screen.cell(row, col) {
                            if cell.is_wide_continuation() {
                                continue;
                            }
                            let style = CellStyle::from_cell(cell);
                            append_cell_style(&mut output, &mut cell_style, style);
                            let contents = cell.contents();
                            if contents.is_empty() {
                                output.push(b' ');
                            } else {
                                output.extend_from_slice(contents.as_bytes());
                            }
                        } else {
                            output.push(b' ');
                        }
                    }
                    output.extend_from_slice(b"\x1b[0m\x1b[K");
                    cell_style = CellStyle::default();
                }
            }
            render_pane_scrollbar(
                &mut output,
                pane,
                &window.options,
                options,
                history_limit,
            );
        }
        let mut layout = Vec::new();
        for pane in &window.panes {
            layout.extend_from_slice(&pane.id.to_le_bytes());
            for value in [pane.rect.x, pane.rect.y, pane.rect.cols, pane.rect.rows] {
                layout.extend_from_slice(&value.to_le_bytes());
            }
        }
        layout.push(u8::from(window.zoomed));
        let separators_start = output.len();
        render_layout_separators(&mut output, window);
        layout.extend_from_slice(&output[separators_start..]);
        if let Some(message) = pane_prompt_message
            && let Some(active) = window
                .panes
                .iter()
                .find(|pane| pane.id == window.active_pane)
        {
            output.extend_from_slice(
                format!(
                    "\x1b[{};{}H\x1b[K{}",
                    active.rect.y.saturating_add(active.rect.rows),
                    active.rect.x + 1,
                    message
                )
                .as_bytes(),
            );
        }
        output.extend_from_slice(&status_output);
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
        cursor.write(&mut output);
        let overlay_start = output.len();
        if let Some(tree_mode) = client.and_then(|client| client.tree_mode.as_ref()) {
            render_tree_mode_overlay(&mut output, tree_mode, session.size);
        } else if let Some(buffer_mode) = client.and_then(|client| client.buffer_mode.as_ref()) {
            render_buffer_mode_overlay(&mut output, buffer_mode, session.size);
        } else if let Some(client_mode) = client.and_then(|client| client.client_mode.as_ref()) {
            render_client_mode_overlay(&mut output, client_mode, session.size);
        } else if let Some(panes_mode) = client.and_then(|client| client.panes_mode.as_ref()) {
            render_panes_mode_overlay(&mut output, panes_mode, session.size);
        }
        let overlays = output[overlay_start..].to_vec();
        if let Some(end) = self.modes.as_ref().and_then(|modes| modes.capabilities.sync_end) {
            output.extend_from_slice(end);
        }
        DisplayFrame {
            bytes: output,
            chrome: DisplayChrome {
                forced_sync_revision: self.forced_sync_revision,
                status: status_output,
                layout,
                overlays,
            },
            modes: self.modes.as_ref().map(|modes| modes.desired),
            must_deliver,
        }
    }
}

#[derive(Default)]
pub(super) struct AttachEncoder {
    size: Option<Size>,
    parser: Option<vt100::Parser>,
    chrome: Option<DisplayChrome>,
    previous: Vec<u8>,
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

    pub(super) fn deliver(
        &mut self,
        frame: DisplayFrame,
        size: Size,
        redraw: bool,
        write: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let chrome_redrawn = self.chrome.as_ref() != Some(&frame.chrome);
        self.deliver_bytes(frame.bytes, size, redraw, chrome_redrawn, frame.must_deliver, write)?;
        self.chrome = Some(frame.chrome);
        Ok(())
    }

    fn deliver_bytes(
        &mut self,
        full: Vec<u8>,
        size: Size,
        redraw: bool,
        chrome_redrawn: bool,
        must_deliver: bool,
        write: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let render = if self.needs_clear(size, redraw) {
            self.previous = Vec::new();
            self.parser = Some(vt100::Parser::new(
                NonZeroU16::new(size.rows().max(1)).unwrap(),
                NonZeroU16::new(size.cols().max(1)).unwrap(),
                10_000,
            ));
            self.parser.as_mut().unwrap().process(&full);
            full
        } else {
            let parser = self.parser.as_mut().expect("parser for delivered size");
            let before = parser.screen().clone();
            parser.process(&full);
            let after = parser.screen();
            // Screen diffs cannot represent OSC/DCS or bell delivery.
            if must_deliver
                || full.windows(2).any(|bytes| bytes == b"\x1b]" || bytes == b"\x1bP")
                || full.contains(&0x07)
            {
                full
            } else {
                match render_screen_delta(&before, after) {
                    Ok(Some(delta)) if chrome_redrawn && full.starts_with(terminal::SYNC_BEGIN) => {
                        let mut bracketed = terminal::SYNC_BEGIN.to_vec();
                        bracketed.extend_from_slice(&delta);
                        bracketed.extend_from_slice(terminal::SYNC_END);
                        bracketed
                    }
                    Ok(Some(delta)) => delta,
                    Ok(None) => Vec::new(),
                    Err(()) => full,
                }
            }
        };
        if !render.is_empty() && (must_deliver || render != self.previous) {
            if let Err(error) = write(&render) {
                *self = Self::default();
                return Err(error);
            }
            if must_deliver {
                self.previous = Vec::new();
            } else {
                self.previous = render;
            }
        }
        self.size = Some(size);
        Ok(())
    }
}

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
        for _ in 0..2 {
            encoder.deliver_bytes(b"\x07".to_vec(), size, false, false, true, |bytes| {
                observed.extend_from_slice(bytes);
                Ok(())
            }).expect("deliver bell");
        }
        assert_eq!(observed, b"\x07\x07");
        let mut writer = PartialWriter(0);
        let error = encoder.deliver_bytes(b"\x07".to_vec(), size, false, false, true, |bytes| {
            crate::protocol::write_render(&mut writer, bytes)
        }).expect_err("partial frame is not delivered");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(writer.0, 3, "resume writing after interrupt and short write");
        assert!(encoder.needs_clear(size, false));
    }
}
