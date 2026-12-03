use super::{DisplayCursor, DisplayFrame, DisplaySnapshot, prompt_column};
use super::super::{
    AttachedPrompt, Axis, BufferMode, CellStyle, ClientMode, Colour, CopyModeState, FxHashMap,
    HashMap, Pane, PaneDisplayMode, Parser, Rect, Session, Size, TreeMode, Window, append_cell_style,
    display_prompt_input, effective_pane_option, format_display_width, pane_content_rect,
    pane_scrollbar_layout, parse_on_off, parse_pane_scrollbar_style, render_format_with_options,
    scrollbar_style_codes, separator_touches_active_pane, strip_copy_mode_alignment,
    strip_status_styles, take_display_width, terminal, window_alert_flags,
};

impl DisplaySnapshot<'_> {
    pub(in crate::server) fn compose(&self, clear: bool, effect: Option<&[u8]>) -> DisplayFrame {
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
        if let Some(modes) = &self.modes {
            if let Some(begin) = modes.capabilities.sync_begin {
                output.extend_from_slice(begin);
            }
            terminal::mode_diff(modes.previous, modes.desired, &modes.capabilities, &mut output);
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
                let screen = pane.terminal.parser.screen();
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
        render_layout_separators(&mut output, window);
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
        if let Some(tree_mode) = client.and_then(|client| client.tree_mode.as_ref()) {
            render_tree_mode_overlay(&mut output, tree_mode, session.size);
        } else if let Some(buffer_mode) = client.and_then(|client| client.buffer_mode.as_ref()) {
            render_buffer_mode_overlay(&mut output, buffer_mode, session.size);
        } else if let Some(client_mode) = client.and_then(|client| client.client_mode.as_ref()) {
            render_client_mode_overlay(&mut output, client_mode, session.size);
        } else if let Some(panes_mode) = client.and_then(|client| client.panes_mode.as_ref()) {
            render_panes_mode_overlay(&mut output, panes_mode, session.size);
        }
        if let Some(end) = self.modes.as_ref().and_then(|modes| modes.capabilities.sync_end) {
            output.extend_from_slice(end);
        }
        DisplayFrame { bytes: output }
    }
}

fn render_copy_mode_position(
    output: &mut Vec<u8>,
    rect: Rect,
    mode: &CopyModeState,
    parser: &Parser,
    format: &str,
    options: &HashMap<String, String>,
) {
    if mode.hide_position || format.is_empty() {
        return;
    }
    let position_limit = mode.position_limit(parser);
    let values = [
        ("copy_position", mode.scroll_offset.to_string()),
        ("copy_position_limit", position_limit.to_string()),
        ("copy_cursor_x", mode.cursor_x.to_string()),
        ("copy_cursor_y", mode.cursor.row.to_string()),
        (
            "copy_line_numbers",
            if mode.line_numbers { "1" } else { "0" }.to_owned(),
        ),
        (
            "selection_present",
            if mode.selection_present() { "1" } else { "0" }.to_owned(),
        ),
        (
            "selection_active",
            if mode.selection_is_active() { "1" } else { "0" }.to_owned(),
        ),
        (
            "rectangle_toggle",
            if mode.rectangle_selection() { "1" } else { "0" }.to_owned(),
        ),
        (
            "refresh_active",
            if mode.refresh_active() { "1" } else { "0" }.to_owned(),
        ),
    ];
    let expanded = render_format_with_options(format, &values, options);
    let (alignment, expanded) = strip_copy_mode_alignment(&expanded);
    let plain = strip_status_styles(&expanded);
    let width = format_display_width(&plain);
    let cols = usize::from(rect.cols);
    let line_number_width = if mode.line_numbers {
        copy_mode_line_number_width_from_mode(mode, parser)
    } else {
        0
    };
    let content_cols = cols.saturating_sub(line_number_width);
    if width == 0 || width > content_cols {
        return;
    }
    let offset = match alignment {
        "left" => 0,
        "centre" | "center" => content_cols.saturating_sub(width) / 2,
        _ => content_cols.saturating_sub(width),
    } + line_number_width;
    output.extend_from_slice(
        format!(
            "\x1b[{};{}H",
            rect.y.saturating_add(1),
            rect.x
                .saturating_add(u16::try_from(offset).unwrap_or(u16::MAX))
                + 1
        )
        .as_bytes(),
    );
    output.extend_from_slice(render_status_styles(&expanded).as_bytes());
    output.extend_from_slice(b"\x1b[K");
}

fn copy_mode_line_number_width_from_mode(mode: &CopyModeState, parser: &Parser) -> usize {
    let lines = mode
        .position_limit(parser)
        .saturating_add(usize::from(parser.screen().size().0.get()))
        .saturating_add(1);
    let mut digits: usize = 1;
    let mut value = lines;
    while value >= 10 {
        value /= 10;
        digits += 1;
    }
    digits.max(3).saturating_add(1)
}

fn render_pane_scrollbar(
    output: &mut Vec<u8>,
    pane: &Pane,
    window_options: &HashMap<String, String>,
    global: &HashMap<String, String>,
    history_limit: usize,
) {
    let Some(layout) = pane_scrollbar_layout(pane, window_options, global, history_limit) else {
        return;
    };
    let style = effective_pane_option(pane, window_options, global, "pane-scrollbars-style")
        .unwrap_or("bg=themedarkgrey,fg=themelightgrey,width=1,pad=0");
    let (bg, fg, _, _) = parse_pane_scrollbar_style(style);
    let pane_x = usize::from(pane.rect.x);
    let pane_y = usize::from(pane.rect.y);
    let pane_cols = usize::from(pane.rect.cols);
    let scrollbar_x = if layout.position_left {
        pane_x
    } else {
        pane_x.saturating_add(pane_cols.saturating_sub(layout.width))
    };
    let pad_x = if layout.position_left {
        scrollbar_x.saturating_add(layout.width)
    } else {
        scrollbar_x.saturating_sub(layout.pad)
    };
    let (track_bg, track_fg) = scrollbar_style_codes(bg, fg, false);
    let (slider_bg, slider_fg) = scrollbar_style_codes(bg, fg, true);
    for row in 0..usize::from(pane.rect.rows) {
        let terminal_row = pane_y.saturating_add(row).saturating_add(1);
        if layout.pad > 0 {
            output.extend_from_slice(
                format!(
                    "\x1b[{terminal_row};{}H\x1b[0m{}",
                    pad_x.saturating_add(1),
                    " ".repeat(layout.pad)
                )
                .as_bytes(),
            );
        }
        let slider =
            row >= layout.slider_top && row < layout.slider_top.saturating_add(layout.slider_rows);
        let (background, foreground) = if slider {
            (slider_bg, slider_fg)
        } else {
            (track_bg, track_fg)
        };
        output.extend_from_slice(
            format!(
                "\x1b[{terminal_row};{}H\x1b[{background}m\x1b[{foreground}m{}\x1b[0m",
                scrollbar_x.saturating_add(1),
                " ".repeat(layout.width)
            )
            .as_bytes(),
        );
    }
}

fn render_layout_separators(output: &mut Vec<u8>, window: &Window) {
    if window.zoomed {
        return;
    }
    let mut separators = Vec::new();
    window.layout.separators(window.layout_rect(), &mut separators);
    let mut cells = FxHashMap::<(u16, u16), u8>::default();
    for (x, y, axis) in separators {
        let bit = match axis {
            Axis::Horizontal => 1,
            Axis::Vertical => 2,
        };
        cells
            .entry((x, y))
            .and_modify(|value| *value |= bit)
            .or_insert(bit);
    }
    let mut cells = cells.into_iter().collect::<Vec<_>>();
    cells.sort_unstable_by_key(|&((x, y), _)| (x, y));
    for ((x, y), kind) in cells {
        let glyph = match kind {
            1 => "│",
            2 => "─",
            _ => "┼",
        };
        let active = separator_touches_active_pane(window, x, y, kind);
        let active_color = window
            .pane(window.active_pane)
            .map(|pane| {
                if pane.copy_mode.is_some() {
                    33
                } else if window.synchronize_panes {
                    31
                } else {
                    32
                }
            })
            .unwrap_or(32);
        let style = active
            .then_some(active_color)
            .map_or_else(String::new, |color| format!("\x1b[{color}m"));
        let reset = if active { "\x1b[39m" } else { "" };
        output.extend_from_slice(
            format!(
                "\x1b[{};{}H\x1b[0m{}{}{}",
                y.saturating_add(1),
                x.saturating_add(1),
                style,
                glyph,
                reset
            )
            .as_bytes(),
        );
    }
}

fn render_status_line(
    output: &mut Vec<u8>,
    session: &Session,
    active_window: &Window,
    client_prefix: bool,
    global_options: &HashMap<String, String>,
    message: Option<&str>,
    prompt: Option<&str>,
) {
    let effective_options: std::borrow::Cow<'_, HashMap<String, String>> =
        if session.options.is_empty() {
            std::borrow::Cow::Borrowed(global_options)
        } else {
            std::borrow::Cow::Owned(
                global_options
                    .iter()
                    .chain(&session.options)
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            )
        };
    let options = effective_options.as_ref();
    if options
        .get("status")
        .is_some_and(|value| !parse_on_off(value).unwrap_or(true))
    {
        return;
    }
    let cols = usize::from(session.size.cols().max(1));
    let row = if options
        .get("status-position")
        .is_some_and(|value| value == "top")
    {
        1
    } else {
        session.size.rows().max(1)
    };
    output.extend_from_slice(format!("\x1b[{row};1H\x1b[K").as_bytes());
    append_status_base(output, options);
    if let Some(message) = message.or(prompt) {
        let message = message.lines().next().unwrap_or("");
        output.extend_from_slice(take_display_width(message, cols, false).as_bytes());
        output.extend_from_slice(b"\x1b[0m");
        return;
    }
    let left_format = options.get("status-left").map_or("", String::as_str);
    let mut left = render_status_span(left_format, session, active_window, client_prefix, options);
    let status_window_format = options
        .get("window-status-format")
        .map_or("#I:#W", String::as_str);
    let current_window_format = options
        .get("window-status-current-format")
        .map_or("#I:#W", String::as_str);
    let windows = session
        .windows
        .iter()
        .map(|window| {
            let format = if window.index == session.active_window {
                current_window_format
            } else {
                status_window_format
            };
            render_status_span(format, session, window, client_prefix, options)
        })
        .collect::<Vec<_>>();
    let right_format = options.get("status-right").map_or("", String::as_str);
    let mut right = render_status_span(right_format, session, active_window, client_prefix, options);
    let left_length = options
        .get("status-left-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(32);
    left.truncate(left_length.min(cols));
    if !right.plain.is_empty() {
        let right_limit = cols.saturating_sub(left.plain_width().saturating_add(1));
        right.truncate_from_end(right_limit);
    }
    let reserved = left.plain_width()
        + if right.plain.is_empty() {
            0
        } else {
            right.plain_width() + 2
        };
    let window_area = cols.saturating_sub(reserved);
    let active_position = session
        .windows
        .iter()
        .position(|window| window.index == session.active_window)
        .unwrap_or(0);
    let (start, end) = visible_window_range(&windows, active_position, window_area);
    output.extend_from_slice(left.styled.as_bytes());
    output.extend_from_slice(b"\x1b[0m");
    append_status_base(output, options);
    let mut used = left.plain_width();
    if start < end {
        for (index, window) in windows.iter().enumerate().take(end).skip(start) {
            if index > start {
                output.push(b' ');
                used += 1;
            }
            let styled = if window.plain_width() <= window_area {
                window.styled.as_str()
            } else {
                window.plain.as_str()
            };
            if session.windows[index].index == session.active_window {
                output.extend_from_slice(b"\x1b[4m");
            }
            output.extend_from_slice(styled.as_bytes());
            output.extend_from_slice(b"\x1b[0m");
            append_status_base(output, options);
            used += window.plain_width();
        }
    }
    let right_width = if right.plain.is_empty() { 0 } else { right.plain_width() };
    output.extend(std::iter::repeat_n(b' ', cols.saturating_sub(used + right_width)));
    if right_width > 0 {
        output.extend_from_slice(right.styled.as_bytes());
    }
    output.extend_from_slice(b"\x1b[0m");
}

fn append_status_base(output: &mut Vec<u8>, options: &HashMap<String, String>) {
    for (key, fallback, background) in [("status-bg", "black", true), ("status-fg", "white", false)] {
        let colour = options
            .get(key)
            .and_then(|value| Colour::parse(value))
            .or_else(|| Colour::parse(fallback));
        if let Some(colour) = colour {
            output.extend_from_slice(colour.sgr(background).as_bytes());
        }
    }
}

struct StatusSpan {
    styled: String,
    plain: String,
}

impl StatusSpan {
    fn plain_width(&self) -> usize {
        format_display_width(&self.plain)
    }

    fn truncate(&mut self, limit: usize) {
        if self.plain_width() <= limit {
            return;
        }
        self.plain = take_display_width(&self.plain, limit, false);
        self.styled = self.plain.clone();
    }

    fn truncate_from_end(&mut self, limit: usize) {
        if self.plain_width() <= limit {
            return;
        }
        self.plain = take_display_width(&self.plain, limit, true);
        self.styled = self.plain.clone();
    }
}

fn visible_window_range(windows: &[StatusSpan], active: usize, area: usize) -> (usize, usize) {
    if windows.is_empty() {
        return (0, 0);
    }
    let active = active.min(windows.len() - 1);
    let mut start = active;
    let mut end = active + 1;
    let mut width = windows[active].plain_width();
    while end < windows.len()
        && width
            .saturating_add(1)
            .saturating_add(windows[end].plain_width())
            <= area
    {
        width = width
            .saturating_add(1)
            .saturating_add(windows[end].plain_width());
        end += 1;
    }
    while start > 0
        && width
            .saturating_add(1)
            .saturating_add(windows[start - 1].plain_width())
            <= area
    {
        width = width
            .saturating_add(1)
            .saturating_add(windows[start - 1].plain_width());
        start -= 1;
    }
    (start, end)
}
fn render_status_span(
    format: &str,
    session: &Session,
    window: &Window,
    client_prefix: bool,
    options: &HashMap<String, String>,
) -> StatusSpan {
    let format = format
        .replace("#I", &window.index.to_string())
        .replace("#W", &window.name)
        .replace("#S", &session.name);
    let values = [
        ("session_id", format!("${}", session.id)),
        ("session_name", session.name.clone()),
        ("window_index", window.index.to_string()),
        ("window_id", format!("@{}", window.id)),
        ("window_name", window.name.clone()),
        (
            "window_zoomed_flag",
            if window.zoomed { "1" } else { "0" }.to_owned(),
        ),
        (
            "window_bell_flag",
            if window.bell_alert { "1" } else { "0" }.to_owned(),
        ),
        ("window_flags", window_alert_flags(window)),
        (
            "window_active",
            if window.index == session.active_window {
                "1"
            } else {
                "0"
            }
            .to_owned(),
        ),
        (
            "client_prefix",
            if client_prefix { "1" } else { "0" }.to_owned(),
        ),
    ];
    let expanded = render_format_with_options(&format, &values, options);
    StatusSpan {
        styled: render_status_styles(&expanded),
        plain: strip_status_styles(&expanded),
    }
}

fn render_status_styles(value: &str) -> String {
    let mut output = String::new();
    let mut index = 0;
    while index < value.len() {
        if value[index..].starts_with("#[")
            && let Some(end) = value[index + 2..].find(']')
        {
            let style = &value[index + 2..index + 2 + end];
            output.push_str(match style {
                "dim" => "\x1b[2m",
                "fg=green" => "\x1b[32m",
                "fg=yellow" => "\x1b[33m",
                "fg=red" => "\x1b[31m",
                "fg=white" => "\x1b[37m",
                "default" => "\x1b[0m",
                _ => "",
            });
            index += end + 3;
            continue;
        }
        let character = value[index..]
            .chars()
            .next()
            .expect("status format index is on a character boundary");
        output.push(character);
        index += character.len_utf8();
    }
    output
}

fn render_tree_mode_overlay(output: &mut Vec<u8>, mode: &TreeMode, size: Size) {
    output.extend_from_slice(b"\x1b[?25l");
    let rows = usize::from(size.rows().max(1));
    let cols = usize::from(size.cols().max(1));
    let visible = rows.saturating_sub(1);
    for (index, entry) in mode.entries.iter().take(visible).enumerate() {
        let row = index + 1;
        let text = if format_display_width(&entry.text) > cols {
            take_display_width(&entry.text, cols, false)
        } else {
            entry.text.clone()
        };
        output.extend_from_slice(format!("\x1b[{row};1H\x1b[K").as_bytes());
        if index == mode.cursor {
            output.extend_from_slice(b"\x1b[7m");
        }
        output.extend_from_slice(text.as_bytes());
        if index == mode.cursor {
            output.extend_from_slice(b"\x1b[27m");
        }
    }
    let footer = if let Some(label) = mode.confirmation_label.as_ref() {
        format!("{label}? (y/n)")
    } else if let Some(input) = mode.filter_input.as_ref() {
        format!("filter: {}", String::from_utf8_lossy(input))
    } else if mode.no_matches {
        "no matches".to_owned()
    } else {
        String::new()
    };
    if !footer.is_empty() {
        let footer = if format_display_width(&footer) > cols {
            take_display_width(&footer, cols, false)
        } else {
            footer
        };
        output.extend_from_slice(format!("\x1b[{rows};1H\x1b[K{footer}").as_bytes());
    }
}

fn render_buffer_mode_overlay(output: &mut Vec<u8>, mode: &BufferMode, size: Size) {
    let footer = mode
        .filter_input
        .as_ref()
        .map(|input| format!("filter: {}", String::from_utf8_lossy(input)))
        .or_else(|| mode.no_matches.then_some("no matches".to_owned()));
    let texts = mode
        .entries
        .iter()
        .map(|entry| entry.text.clone())
        .collect::<Vec<_>>();
    render_list_mode_overlay(output, &texts, mode.cursor, footer.as_deref(), size);
}

fn render_client_mode_overlay(output: &mut Vec<u8>, mode: &ClientMode, size: Size) {
    let footer = mode
        .filter_input
        .as_ref()
        .map(|input| format!("filter: {}", String::from_utf8_lossy(input)))
        .or_else(|| mode.no_matches.then_some("no matches".to_owned()));
    let texts = mode
        .entries
        .iter()
        .map(|entry| entry.text.clone())
        .collect::<Vec<_>>();
    render_list_mode_overlay(output, &texts, mode.cursor, footer.as_deref(), size);
}

fn render_panes_mode_overlay(output: &mut Vec<u8>, mode: &PaneDisplayMode, size: Size) {
    let texts = mode
        .entries
        .iter()
        .map(|entry| render_status_styles(&entry.text))
        .collect::<Vec<_>>();
    render_list_mode_overlay(output, &texts, usize::MAX, None, size);
}

fn render_list_mode_overlay(
    output: &mut Vec<u8>,
    texts: &[String],
    cursor: usize,
    footer: Option<&str>,
    size: Size,
) {
    output.extend_from_slice(b"\x1b[?25l");
    let rows = usize::from(size.rows().max(1));
    let cols = usize::from(size.cols().max(1));
    let visible = rows.saturating_sub(1);
    for (index, text) in texts.iter().take(visible).enumerate() {
        let row = index + 1;
        let text = if format_display_width(text) > cols {
            take_display_width(text, cols, false)
        } else {
            text.clone()
        };
        output.extend_from_slice(format!("\x1b[{row};1H\x1b[K").as_bytes());
        if index == cursor {
            output.extend_from_slice(b"\x1b[7m");
        }
        output.extend_from_slice(text.as_bytes());
        if index == cursor {
            output.extend_from_slice(b"\x1b[27m");
        }
    }
    if let Some(footer) = footer {
        let footer = if format_display_width(footer) > cols {
            take_display_width(footer, cols, false)
        } else {
            footer.to_owned()
        };
        output.extend_from_slice(format!("\x1b[{rows};1H\x1b[K{footer}").as_bytes());
    }
}
