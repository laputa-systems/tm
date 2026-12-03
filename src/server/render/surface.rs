use std::io::Write;
use std::ops::Range;
use std::sync::Arc;

use crate::model::Size;

use super::{DisplayCursor, append_cell_style};
use super::super::CellStyle;

#[derive(Default)]
pub(in crate::server) struct SurfaceInput {
    panes: Layer,
    chrome: Option<Layer>,
    cells: Vec<Cell>,
    style: CellStyle,
}

#[derive(Default, PartialEq, Eq)]
struct Layer {
    commands: Vec<Command>,
    text: String,
}

#[derive(PartialEq, Eq)]
enum Command {
    Position(u16, u16),
    Erase(CellStyle),
    Text(Range<usize>, CellStyle),
    Cells { stored: usize, width: usize },
}

impl SurfaceInput {
    fn layer(&mut self) -> &mut Layer {
        self.chrome.as_mut().unwrap_or(&mut self.panes)
    }
    pub(in crate::server) fn position(&mut self, row: u16, col: u16) {
        self.layer().commands.push(Command::Position(row, col));
    }

    pub(in crate::server) fn style(&mut self, style: CellStyle) {
        self.style = style;
    }

    pub(in crate::server) fn erase_line(&mut self) {
        let style = self.style;
        self.layer().commands.push(Command::Erase(style));
    }

    pub(in crate::server) fn text(&mut self, text: &str) {
        let style = self.style;
        let layer = self.layer();
        let start = layer.text.len();
        layer.text.push_str(text);
        if start != layer.text.len() {
            if let Some(Command::Text(range, previous_style)) = layer.commands.last_mut()
                && *previous_style == style
            {
                range.end = layer.text.len();
            } else {
                layer.commands.push(Command::Text(start..layer.text.len(), style));
            }
        }
    }

    pub(super) fn pane_cells<'a>(
        &mut self,
        row: impl Iterator<Item = (Option<&'a vt100::Cell>, bool, Option<&'a Arc<String>>)>,
    ) {
        let mut stored = 0;
        let mut width = 0;
        for (cell, inverse, link) in row {
            let cell = match cell {
                Some(cell) if !cell.is_default() || link.is_some() => {
                    Cell::Pane(cell.clone(), inverse, link.cloned())
                }
                _ if inverse => Cell::Drawn(DrawnCell {
                    style: CellStyle { inverse, ..CellStyle::default() },
                    ..DrawnCell::default()
                }),
                _ => {
                    width += 1;
                    continue;
                }
            };
            self.cells.resize_with(self.cells.len() + width - stored, Cell::default);
            self.cells.push(cell);
            stored = width + 1;
            width += 1;
        }
        if width != 0 {
            self.layer().commands.push(Command::Cells { stored, width });
        }
    }

    pub(super) fn chrome(&mut self) {
        self.chrome = Some(Layer::default());
    }
}

const WIDE: u8 = 0x40;
const LENGTH: u8 = 0x3f;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Cell {
    Pane(vt100::Cell, bool, Option<Arc<String>>),
    Drawn(DrawnCell),
    Continuation,
}

impl Default for Cell {
    fn default() -> Self {
        Self::Drawn(DrawnCell::default())
    }
}

impl Cell {
    fn wide(&self) -> bool {
        match self {
            Self::Pane(cell, ..) => cell.is_wide(),
            Self::Drawn(cell) => cell.length & WIDE != 0,
            Self::Continuation => false,
        }
    }

    fn continuation(&self) -> bool {
        match self {
            Self::Pane(cell, ..) => cell.is_wide_continuation(),
            Self::Drawn(_) => false,
            Self::Continuation => true,
        }
    }

    fn style(&self) -> CellStyle {
        match self {
            Self::Pane(cell, inverse, _) => CellStyle {
                inverse: *inverse || cell.inverse(),
                ..CellStyle::from_cell(cell)
            },
            Self::Drawn(cell) => cell.style,
            Self::Continuation => CellStyle::default(),
        }
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Self::Pane(cell, ..) => cell.contents().as_bytes(),
            Self::Drawn(cell) => cell.bytes(),
            Self::Continuation => b"",
        }
    }

    fn append(&mut self, character: char) {
        if let Self::Pane(cell, inverse, _) = self {
            let style = CellStyle { inverse: *inverse || cell.inverse(), ..CellStyle::from_cell(cell) };
            *self = Self::Drawn(DrawnCell::new(cell.contents(), style, cell.is_wide()));
        }
        if let Self::Drawn(cell) = self {
            cell.append(character);
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Self::Pane(cell, inverse, link) => !*inverse && link.is_none() && cell.is_default(),
            Self::Drawn(cell) => *cell == DrawnCell::default(),
            Self::Continuation => false,
        }
    }

    fn hyperlink(&self) -> Option<&str> {
        match self {
            Self::Pane(_, _, link) => link.as_deref().map(String::as_str),
            Self::Drawn(_) | Self::Continuation => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DrawnCell {
    contents: [u8; 22],
    style: CellStyle,
    length: u8,
}

impl DrawnCell {
    fn new(text: &str, style: CellStyle, wide: bool) -> Self {
        let text = if text == " " { "" } else { text };
        let mut cell = Self {
            style,
            length: text.len() as u8 | if wide { WIDE } else { 0 },
            ..Self::default()
        };
        cell.contents[..text.len()].copy_from_slice(text.as_bytes());
        cell
    }

    fn bytes(&self) -> &[u8] {
        &self.contents[..usize::from(self.length & LENGTH)]
    }

    fn append(&mut self, character: char) {
        let mut utf8 = [0; 4];
        let bytes = character.encode_utf8(&mut utf8).as_bytes();
        let start = self.bytes().len().max(1);
        if start + bytes.len() <= self.contents.len() {
            if self.bytes().is_empty() {
                self.contents[0] = b' ';
            }
            self.contents[start..start + bytes.len()].copy_from_slice(bytes);
            self.length = (self.length & !LENGTH) | (start + bytes.len()) as u8;
        }
    }
}

pub(super) struct ComposedFrame {
    size: Size,
    rows: Vec<Vec<Cell>>,
    cursor: DisplayCursor,
    chrome: Option<Layer>,
}

impl SurfaceInput {
    pub(super) fn compose(self, size: Size, cursor: DisplayCursor) -> ComposedFrame {
        let cols = usize::from(size.cols());
        let rows = usize::from(size.rows());
        let mut surface = ComposedFrame {
            size,
            rows: (0..rows).map(|_| Vec::new()).collect(),
            cursor: cursor.clamp(size),
            chrome: self.chrome,
        };
        let mut pane_cells = self.cells.into_iter();
        let (mut row, mut col) = (0, 0);
        let chrome = surface.chrome.take();
        for layer in std::iter::once(&self.panes).chain(chrome.as_ref()) {
            for command in &layer.commands {
                match *command {
                    Command::Position(y, x) => {
                        row = usize::from(y.saturating_sub(1)).min(rows - 1);
                        col = usize::from(x.saturating_sub(1)).min(cols - 1);
                    }
                    Command::Erase(style) => {
                        if col < cols {
                            surface.clear_pair_at(row, col);
                            let cells = &mut surface.rows[row];
                            if style == CellStyle::default() {
                                cells.truncate(col);
                            } else {
                                cells.resize_with(cols, Cell::default);
                                cells[col..].fill(Cell::Drawn(DrawnCell { style, ..DrawnCell::default() }));
                            }
                        }
                    }
                    Command::Text(ref range, style) => {
                        for unit in crate::cells::display_units(&layer.text[range.clone()]) {
                            let character = unit.chars().next().expect("nonempty display unit");
                            if character == '\t' {
                                col = (col / 8 * 8 + 8).min(cols - 1);
                            } else if character == '\r' {
                                col = 0;
                            } else if character == '\n' {
                                surface.advance_row(&mut row);
                            } else if !character.is_control() {
                                match crate::cells::display_unit_width(unit, col) {
                                    0 if col > 0 => {
                                        let cells = &mut surface.rows[row];
                                        let mut index = col - 1;
                                        if cells.get(index).is_some_and(Cell::continuation) {
                                            index -= 1;
                                        }
                                        cells.resize_with(cells.len().max(index + 1), Cell::default);
                                        cells[index].append(character);
                                    }
                                    0 => {}
                                    width => {
                                        let cell = Cell::Drawn(DrawnCell::new(unit, style, width == 2));
                                        surface.put(&mut row, &mut col, cell);
                                    }
                                }
                            }
                        }
                    }
                    Command::Cells { stored, width } => {
                        let cells = &pane_cells.as_slice()[..stored];
                        if col + width <= cols
                            && cells.last().is_none_or(|cell| !cell.wide())
                            && cells.first().is_none_or(|cell| !cell.continuation())
                        {
                            surface.clear_pair_at(row, col);
                            surface.clear_pair_at(row, col + width - 1);
                            let cells = &mut surface.rows[row];
                            if stored != 0 {
                                let end = col + stored;
                                cells.resize_with(cells.len().max(end), Cell::default);
                                for (target, source) in cells[col..end]
                                    .iter_mut().zip(pane_cells.by_ref().take(stored))
                                {
                                    *target = source;
                                }
                            }
                            let tail_start = col + stored;
                            let tail_end = col + width;
                            if tail_end >= cells.len() {
                                cells.truncate(tail_start);
                            } else {
                                cells[tail_start..tail_end].fill(Cell::default());
                            }
                            col += width;
                            continue;
                        }
                        for cell in pane_cells.by_ref().take(stored)
                            .chain(std::iter::repeat_with(Cell::default).take(width - stored))
                        {
                            if !cell.continuation() {
                                surface.put(&mut row, &mut col, cell);
                            }
                        }
                    }
                }
            }
        }
        surface.chrome = chrome;
        for cells in &mut surface.rows {
            let len = cells.iter().rposition(|cell| !cell.is_empty()).map_or(0, |col| col + 1);
            cells.truncate(len);
            if len <= cells.capacity() / 2 {
                cells.shrink_to_fit();
            }
        }
        surface
    }
}


impl ComposedFrame {
    pub(super) fn same_chrome(&self, other: &Self) -> bool {
        self.chrome == other.chrome
    }

    fn clear_pair_at(&mut self, row: usize, col: usize) {
        let cells = &mut self.rows[row];
        if let Some(cell) = cells.get(col) {
            if cell.continuation() {
                cells[col - 1] = Cell::default();
            } else if cell.wide() && col + 1 < cells.len() {
                cells[col + 1] = Cell::default();
            }
        }
    }

    fn advance_row(&mut self, row: &mut usize) {
        if *row + 1 < usize::from(self.size.rows()) {
            *row += 1;
        } else {
            self.rows.rotate_left(1);
            self.rows[*row].clear();
        }
    }

    fn put(&mut self, row: &mut usize, col: &mut usize, mut cell: Cell) {
        let cols = usize::from(self.size.cols());
        let mut width = 1 + usize::from(cell.wide());
        if width > cols {
            let text = std::str::from_utf8(cell.bytes()).expect("cell text");
            cell = Cell::Drawn(DrawnCell::new(text, cell.style(), false));
            width = 1;
        }
        if *col + width > cols {
            self.advance_row(row);
            *col = 0;
        }
        self.clear_pair_at(*row, *col);
        if width == 2 {
            self.clear_pair_at(*row, *col + 1);
        }
        let cells = &mut self.rows[*row];
        cells.resize_with(cells.len().max(*col + width), Cell::default);
        if width == 2 {
            cells[*col + 1] = Cell::Continuation;
        }
        cells[*col] = cell;
        *col += width;
    }

    pub(super) fn encode(&self, previous: Option<&Self>, output: &mut Vec<u8>) {
        let mut changed = false;
        for (row, cells) in self.rows.iter().enumerate() {
            if let Some(previous) = previous
                && previous.rows[row] == *cells
            {
                continue;
            }
            if !changed && previous.is_some_and(|previous| previous.cursor.visible()) {
                output.extend_from_slice(b"\x1b[?25l");
            }
            changed = true;
            let _ = write!(output, "\x1b[{};1H", row + 1);
            let mut style = CellStyle::default();
            let mut hyperlink = None;
            for cell in cells {
                if cell.continuation() {
                    continue;
                }
                let next_link = cell.hyperlink();
                if next_link != hyperlink {
                    if let Some(payload) = next_link {
                        output.extend_from_slice(b"\x1b]8;");
                        output.extend_from_slice(payload.as_bytes());
                        output.extend_from_slice(b"\x1b\\");
                    } else {
                        output.extend_from_slice(b"\x1b]8;;\x1b\\");
                    }
                    hyperlink = next_link;
                }
                append_cell_style(output, &mut style, cell.style());
                let bytes = cell.bytes();
                if bytes.is_empty() {
                    output.push(b' ');
                } else {
                    output.extend_from_slice(bytes);
                }
            }
            if hyperlink.is_some() {
                output.extend_from_slice(b"\x1b]8;;\x1b\\");
            }
            output.extend_from_slice(b"\x1b[0m\x1b[K");
        }
        if previous.is_none_or(|previous| previous.cursor != self.cursor)
            || (changed && self.cursor.visible())
        {
            match self.cursor {
                DisplayCursor::Hidden if !changed => output.extend_from_slice(b"\x1b[?25l"),
                DisplayCursor::Visible { row, col }
                    if !changed && previous.is_some_and(|previous| previous.cursor.visible()) =>
                {
                    let _ = write!(output, "\x1b[{row};{col}H");
                }
                cursor => cursor.write(output),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_pane_cells_clear_an_overlapping_wide_glyph_without_extending_the_row() {
        let mut input = SurfaceInput::default();
        input.text("好");
        input.position(1, 2);
        input.pane_cells(std::iter::repeat_n((None, false, None), 10));
        let frame = input.compose(Size::new(20, 2), DisplayCursor::Hidden);
        assert!(frame.rows[0].is_empty());
        assert!(frame.rows[1].is_empty());
    }
}
