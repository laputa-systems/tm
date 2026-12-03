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
    Cells(usize),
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
        let start = self.cells.len();
        self.cells.extend(row.map(|(cell, inverse, link)| match cell {
            Some(cell) => Cell::Pane(cell.clone(), inverse, link.cloned()),
            None => Cell::Drawn(DrawnCell {
                style: CellStyle { inverse, ..CellStyle::default() },
                ..DrawnCell::default()
            }),
        }));
        let end = self.cells.len();
        if start != end {
            self.layer().commands.push(Command::Cells(end - start));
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
            Self::Pane(cell, inverse, _) => !*inverse
                && !cell.has_contents()
                && CellStyle::from_cell(cell) == CellStyle::default(),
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
    cells: Vec<Cell>,
    cursor: DisplayCursor,
    chrome: Option<Layer>,
}

impl SurfaceInput {
    pub(super) fn compose(self, size: Size, cursor: DisplayCursor) -> ComposedFrame {
        let cols = usize::from(size.cols());
        let rows = usize::from(size.rows());
        let mut surface = ComposedFrame {
            size,
            cells: Vec::with_capacity(rows * cols),
            cursor: cursor.clamp(size),
            chrome: self.chrome,
        };
        surface.cells.resize_with(rows * cols, Cell::default);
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
                            surface.cells[row * cols + col..(row + 1) * cols]
                                .fill(Cell::Drawn(DrawnCell { style, ..DrawnCell::default() }));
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
                                        let mut index = row * cols + col - 1;
                                        if surface.cells[index].continuation() {
                                            index -= 1;
                                        }
                                        surface.cells[index].append(character);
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
                    Command::Cells(len) => {
                        let cells = &pane_cells.as_slice()[..len];
                        if col + len <= cols
                            && !cells[len - 1].wide()
                            && !cells[0].continuation()
                        {
                            let start = row * cols + col;
                            surface.clear_pair_at(row, col);
                            surface.clear_pair_at(row, col + len - 1);
                            for (target, source) in surface.cells[start..start + len]
                                .iter_mut().zip(pane_cells.by_ref().take(len))
                            {
                                *target = source;
                            }
                            col += len;
                            continue;
                        }
                        for cell in pane_cells.by_ref().take(len) {
                            if !cell.continuation() {
                                surface.put(&mut row, &mut col, cell);
                            }
                        }
                    }
                }
            }
        }
        surface.chrome = chrome;
        surface
    }
}


impl ComposedFrame {
    pub(super) fn same_chrome(&self, other: &Self) -> bool {
        self.chrome == other.chrome
    }

    fn clear_pair_at(&mut self, row: usize, col: usize) {
        let index = row * usize::from(self.size.cols()) + col;
        if self.cells[index].continuation() {
            self.cells[index - 1] = Cell::default();
        } else if self.cells[index].wide() {
            self.cells[index + 1] = Cell::default();
        }
    }

    fn advance_row(&mut self, row: &mut usize) {
        if *row + 1 < usize::from(self.size.rows()) {
            *row += 1;
        } else {
            let cols = usize::from(self.size.cols());
            self.cells.rotate_left(cols);
            self.cells[*row * cols..].fill(Cell::default());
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
        let index = *row * cols + *col;
        if width == 2 {
            self.clear_pair_at(*row, *col + 1);
            self.cells[index + 1] = Cell::Continuation;
        }
        self.cells[index] = cell;
        *col += width;
    }

    pub(super) fn encode(&self, previous: Option<&Self>, output: &mut Vec<u8>) {
        let cols = usize::from(self.size.cols());
        let mut changed = false;
        for (row, cells) in self.cells.chunks_exact(cols).enumerate() {
            if let Some(previous) = previous
                && previous.cells[row * cols..(row + 1) * cols] == *cells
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
            let end = cells.iter().rposition(|cell| !cell.is_empty()).map_or(0, |col| col + 1);
            for cell in &cells[..end] {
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
