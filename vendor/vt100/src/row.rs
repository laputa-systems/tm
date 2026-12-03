use crate::term::BufWrite as _;
use alloc::{boxed::Box, string::String, sync::Arc, vec::Vec};

#[derive(Clone, Debug, Default)]
struct Links {
    cells: Vec<(u16, Arc<String>)>,
    tabs: Vec<(u16, u16)>,
}

pub(crate) const REPLICA_LINKS_PER_ROW: usize = 8;
pub(crate) const REPLICA_TABS_PER_ROW: usize = 16;

#[derive(Clone, Debug)]
pub struct Row {
    cells: Arc<[crate::Cell]>,
    wrapped: bool,
    replica: bool,
    links: Option<Box<Links>>,
}

impl Row {
    #[cfg(feature = "std")]
    const BACKING_OVERHEAD: usize = 4 * core::mem::size_of::<Self>() + 128;
    #[cfg(feature = "std")]
    const LINK_BYTES: usize = 4 * core::mem::size_of::<(u16, Arc<String>)>();
    #[cfg(feature = "std")]
    const TAB_BYTES: usize = 4 * core::mem::size_of::<(u16, u16)>();

    #[cfg(feature = "std")]
    pub(crate) fn replica_row_bytes(cols: usize) -> Option<usize> {
        cols.checked_mul(core::mem::size_of::<crate::Cell>())?.checked_add(
            2 * core::mem::size_of::<Self>() + 2 * core::mem::size_of::<usize>()
                + core::mem::size_of::<Links>()
                + REPLICA_LINKS_PER_ROW * core::mem::size_of::<(u16, Arc<String>)>()
                + REPLICA_TABS_PER_ROW * core::mem::size_of::<(u16, u16)>(),
        )
    }

    #[cfg(feature = "std")]
    pub(crate) fn charge_retained(&self, budget: &mut crate::checkpoint::RetainedBudget) -> Option<()> {
        use core::mem::size_of;
        const ARC_HEADER: usize = 2 * size_of::<usize>();
        budget.charge_shared(
            Arc::as_ptr(&self.cells).cast::<()>(),
            ARC_HEADER + core::mem::size_of_val(&*self.cells),
        )?;
        if let Some(links) = &self.links {
            budget.charge(size_of::<Links>())?;
            budget.charge(links.cells.capacity() * size_of::<(u16, Arc<String>)>())?;
            budget.charge(links.tabs.capacity() * size_of::<(u16, u16)>())?;
            for (_, link) in &links.cells {
                Self::charge_link(link, budget)?;
            }
        }
        Some(())
    }

    #[cfg(feature = "std")]
    pub(crate) fn charge_link(link: &Arc<String>, budget: &mut crate::checkpoint::RetainedBudget) -> Option<()> {
        budget.charge_shared(
            Arc::as_ptr(link),
            2 * core::mem::size_of::<usize>() + core::mem::size_of::<String>() + link.capacity(),
        )
    }

    #[cfg(feature = "std")]
    pub(crate) fn encode_checkpoint(&self, out: &mut crate::checkpoint::Encoder) -> Option<()> {
        out.short(self.cols())?;
        out.byte(u8::from(self.wrapped))?;
        out.cells(self.cells.len())?;
        for cell in self.cells.iter() {
            cell.encode_checkpoint(out)?;
        }
        out.short(self.links().len().try_into().ok()?)?;
        for (col, link) in self.links() {
            out.short(*col)?;
            out.string(link)?;
        }
        out.short(self.tabs().len().try_into().ok()?)?;
        for &(start, end) in self.tabs() {
            out.short(start)?;
            out.short(end)?;
        }
        Some(())
    }

    #[cfg(feature = "std")]
    pub(crate) fn decode_checkpoint(
        input: &mut crate::checkpoint::Decoder<'_>,
        expected_width: Option<u16>,
    ) -> Option<Self> {
        let cols = input.short()?;
        if expected_width.is_some_and(|width| width != cols) {
            return None;
        }
        let wrapped = input.flag()?;
        input.charge(Self::BACKING_OVERHEAD)?;
        input.cells(usize::from(cols))?;
        let temporary = usize::from(cols) * core::mem::size_of::<crate::Cell>();
        input.require_scratch(temporary)?;
        let mut cells = Vec::with_capacity(usize::from(cols));
        for _ in 0..cols {
            let cell = crate::Cell::decode_checkpoint(input)?;
            if cell.is_wide_continuation() != cells.last().is_some_and(crate::Cell::is_wide) {
                return None;
            }
            cells.push(cell);
        }
        let link_count = input.short()?;
        if link_count > cols {
            return None;
        }
        let mut links = Links::default();
        for _ in 0..link_count {
            let col = input.short()?;
            if col >= cols || links.cells.last().is_some_and(|&(prev, _)| prev >= col)
                || cells[usize::from(col)].is_wide_continuation()
            {
                return None;
            }
            input.charge(Self::LINK_BYTES + 64)?;
            links.cells.push((col, input.link()?));
        }
        let tab_count = input.short()?;
        if tab_count > cols {
            return None;
        }
        for _ in 0..tab_count {
            input.charge(Self::TAB_BYTES)?;
            let start = input.short()?;
            let end = input.short()?;
            if start >= end || end > cols || links.tabs.last().is_some_and(|&(_, prev)| prev > start)
                || cells[usize::from(start)..usize::from(end)].iter().any(|cell| !cell.is_default())
            {
                return None;
            }
            links.tabs.push((start, end));
        }
        let links = (!links.cells.is_empty() || !links.tabs.is_empty()).then(|| Box::new(links));
        input.require_scratch(temporary)?;
        Some(Self { cells: cells.into(), wrapped, replica: false, links })
    }

    pub fn new(cols: u16) -> Self {
        Self {
            cells: core::iter::repeat_n(crate::Cell::new(), usize::from(cols)).collect(),
            wrapped: false,
            replica: false,
            links: None,
        }
    }

    pub(crate) fn bound_metadata(&mut self, mut intern: impl FnMut(Arc<String>) -> Option<Arc<String>>) {
        self.replica = true;
        if let Some(meta) = &mut self.links {
            meta.cells.truncate(REPLICA_LINKS_PER_ROW);
            meta.cells.retain_mut(|(_, link)| {
                if let Some(shared) = intern(Arc::clone(link)) {
                    *link = shared;
                    true
                } else {
                    false
                }
            });
            meta.cells.shrink_to_fit();
            meta.tabs.truncate(REPLICA_TABS_PER_ROW);
            meta.tabs.shrink_to_fit();
        }
        self.trim_metadata();
    }

    fn cells_mut(&mut self) -> &mut [crate::Cell] {
        Arc::make_mut(&mut self.cells)
    }

    pub(crate) fn cols(&self) -> u16 {
        self.cells
            .len()
            .try_into()
            // we limit the number of cols to a u16 (see Size)
            .unwrap()
    }

    pub fn clear(&mut self, attrs: crate::attrs::Attrs) {
        for cell in self.cells_mut() {
            cell.clear(attrs);
        }
        self.wrapped = false;
        self.links = None;
    }

    pub fn reset(&mut self) {
        self.cells_mut().fill(crate::Cell::new());
        self.wrapped = false;
        self.links = None;
    }

    fn cells(&self) -> impl Iterator<Item = &crate::Cell> {
        self.cells.iter()
    }

    pub fn get(&self, col: u16) -> Option<&crate::Cell> {
        self.cells.get(usize::from(col))
    }

    pub fn as_cells(&self) -> &[crate::Cell] {
        &self.cells
    }

    pub fn links(&self) -> &[(u16, Arc<String>)] {
        self.links.as_ref().map_or(&[], |links| &links.cells)
    }

    pub fn tabs(&self) -> &[(u16, u16)] {
        self.links.as_ref().map_or(&[], |meta| &meta.tabs)
    }

    pub fn hyperlink(&self, col: u16) -> Option<&Arc<String>> {
        let links = self.links();
        let index = links.binary_search_by_key(&col, |&(col, _)| col).ok()?;
        Some(&links[index].1)
    }

    pub fn set_hyperlink(&mut self, col: u16, hyperlink: Option<Arc<String>>) {
        if self.links.is_none() && hyperlink.is_none() {
            return;
        }
        let links = &mut self.links.get_or_insert_with(Box::default).cells;
        match (links.binary_search_by_key(&col, |&(col, _)| col), hyperlink) {
            (Ok(index), Some(hyperlink)) => links[index].1 = hyperlink,
            (Err(index), Some(hyperlink)) if !self.replica || links.len() < REPLICA_LINKS_PER_ROW => {
                if self.replica && links.len() == links.capacity() {
                    links.reserve_exact(REPLICA_LINKS_PER_ROW - links.len());
                }
                links.insert(index, (col, hyperlink));
            }
            (Ok(index), None) => { links.remove(index); }
            (Err(_), _) => {}
        }
        self.trim_metadata();
    }

    fn trim_metadata(&mut self) {
        if self.links.as_ref().is_some_and(|meta| meta.cells.is_empty() && meta.tabs.is_empty()) {
            self.links = None;
        }
    }

    pub fn tab(&mut self, start: u16, end: u16) {
        if start >= end || self.cells[usize::from(start)..usize::from(end)]
            .iter().any(|cell| !cell.is_default())
        {
            return;
        }
        let tabs = &mut self.links.get_or_insert_with(Box::default).tabs;
        tabs.retain(|&(left, right)| right <= start || left >= end);
        if self.replica {
            if tabs.len() == REPLICA_TABS_PER_ROW {
                return;
            }
            if tabs.len() == tabs.capacity() {
                tabs.reserve_exact(REPLICA_TABS_PER_ROW - tabs.len());
            }
        }
        let at = tabs.partition_point(|&(left, _)| left < start);
        tabs.insert(at, (start, end));
    }

    pub fn get_mut(&mut self, col: u16) -> Option<&mut crate::Cell> {
        if let Some(meta) = &mut self.links {
            meta.tabs.retain(|&(start, end)| col < start || col >= end);
            self.trim_metadata();
        }
        self.cells_mut().get_mut(usize::from(col))
    }

    /// Inserts empty cells without changing the size of the row.
    ///
    /// Cells at the end are dropped.
    pub fn insert(&mut self, i: u16, count: u16) {
        let count = usize::from(count).min(self.cells.len() - usize::from(i));
        if count == 0 {
            // Always "truncate", even when `count` is 0. However, because we
            // didn't actually insert any cells, we don't need to follow the
            // whole truncation procedure in `Self::set_truncated`; we can just
            // clear the `wrapped` flag.
            self.wrapped = false;
            return;
        }

        let cells = self.cells_mut();
        let is_wide_continuation = cells.get_mut(usize::from(i)).is_some_and(|cell| {
            let is_wc = cell.is_wide_continuation();
            if is_wc {
                cell.set_wide_continuation(false);
            }
            is_wc
        });

        let slice = &mut cells[usize::from(i)..];
        slice.rotate_right(count);
        slice[..count].fill(crate::Cell::new());
        if let Some(links) = &mut self.links {
            let count = u16::try_from(count).unwrap();
            links.cells.retain_mut(|(col, _)| {
                if *col >= i {
                    let Some(next) = col.checked_add(count) else { return false };
                    *col = next;
                }
                true
            });
            links.tabs.retain_mut(|(start, end)| {
                if *start >= i {
                    let Some(next) = end.checked_add(count) else { return false };
                    *start += count;
                    *end = next;
                    true
                } else {
                    *end <= i
                }
            });
        }
        if is_wide_continuation {
            self.get_mut(i).unwrap().set_wide_continuation(true);
        }
        self.set_truncated();
    }

    /// Removes cells without changing the size of the row.
    ///
    /// Empty cells are added to the end.
    pub fn remove(&mut self, range: core::ops::Range<u16>) {
        self.wrapped = false;
        if range.start >= range.end {
            return;
        }

        self.clear_wide(range.start);
        let last = range.end - 1;
        if last != range.start {
            self.clear_wide(last);
        }

        let count = usize::from(range.end - range.start);
        let slice = &mut self.cells_mut()[usize::from(range.start)..];
        slice[..count].fill(crate::Cell::new());
        slice.rotate_left(count);
        if let Some(links) = &mut self.links {
            links.cells.retain_mut(|(col, _)| {
                if range.contains(col) {
                    return false;
                }
                if *col >= range.end {
                    *col -= range.end - range.start;
                }
                true
            });
            links.tabs.retain_mut(|(start, end)| {
                if *start >= range.end {
                    *start -= range.end - range.start;
                    *end -= range.end - range.start;
                    true
                } else {
                    *end <= range.start
                }
            });
        }
        self.trim_metadata();
    }

    pub fn erase(&mut self, i: u16, attrs: crate::attrs::Attrs) {
        let wide = self.cells[usize::from(i)].is_wide();
        self.clear_wide(i);
        self.cells_mut()[usize::from(i)].clear(attrs);
        if let Some(meta) = &mut self.links {
            meta.tabs.retain(|&(start, end)| i < start || i >= end);
        }
        self.set_hyperlink(i, None);
        // `wide` is captured pre-erase on purpose: a 2-wide char occupies the
        // logical last column at cols() - 2. saturating_sub guards the
        // degenerate case of an orphaned wide cell in a one-column row, where
        // cols() - 2 would underflow.
        if i == self.cols().saturating_sub(if wide { 2 } else { 1 }) {
            self.wrapped = false;
        }
    }

    pub fn truncate(&mut self, len: u16) {
        if usize::from(len) < self.cells.len() {
            self.cells = Arc::from(&self.cells[..usize::from(len)]);
        }
        self.set_truncated();
    }

    fn set_truncated(&mut self) {
        self.wrapped = false;
        let mut retained = self.cols();
        if let Some(last_cell) = self.cells_mut().last_mut() {
            if last_cell.is_wide() {
                last_cell.clear(*last_cell.attrs());
                retained -= 1;
            }
        }
        if let Some(links) = &mut self.links {
            let end = links.cells.partition_point(|&(col, _)| col < retained);
            links.cells.truncate(end);
            links.tabs.retain(|&(_, end)| end <= retained);
        }
        self.trim_metadata();
    }

    fn grow_unchecked(&mut self, len: u16, cell: crate::Cell) {
        debug_assert!(self.cells.len() < usize::from(len));
        let additional = usize::from(len) - self.cells.len();
        self.cells = self.cells.iter().cloned().chain(core::iter::repeat_n(cell, additional)).collect();
        self.wrapped = false;
    }

    /// Like [`Self::resize`], but never decreases the size of the row.
    pub fn grow(&mut self, len: u16, cell: crate::Cell) {
        if self.cells.len() < usize::from(len) {
            self.grow_unchecked(len, cell);
        }
    }

    pub fn resize(&mut self, len: u16, cell: crate::Cell) {
        match usize::from(len).cmp(&self.cells.len()) {
            core::cmp::Ordering::Equal => {}
            core::cmp::Ordering::Less => {
                self.truncate(len);
            }
            core::cmp::Ordering::Greater => {
                self.grow_unchecked(len, cell);
            }
        }
    }

    /// Trims trailing blank cells from the row.
    pub fn trim(&mut self) {
        let excess = self
            .cells
            .iter()
            .rev()
            .take_while(|c| **c == crate::cell::Cell::DEFAULT)
            .count();
        let tab_end = self.links.as_ref().and_then(|meta| meta.tabs.last()).map_or(0, |&(_, end)| usize::from(end));
        let len = (self.cells.len() - excess).max(tab_end);
        if len != self.cells.len() {
            self.cells = Arc::from(&self.cells[..len]);
        }
    }

    pub fn wrap(&mut self, wrap: bool) {
        self.wrapped = wrap;
    }

    pub fn wrapped(&self) -> bool {
        self.wrapped
    }

    pub fn clear_wide(&mut self, col: u16) {
        let col_idx = usize::from(col);
        let cell = &self.cells[col_idx];
        let other = if cell.is_wide() {
            let next = col_idx + 1;
            if next >= self.cells.len() {
                // Wide char at the last column with no continuation
                // (e.g. a shrinking resize that split the pair).
                // Clear the cell in place instead of indexing past
                // the end.
                let attrs = *self.cells[col_idx].attrs();
                self.cells_mut()[col_idx].clear(attrs);
                self.set_hyperlink(col, None);
                return;
            }
            &mut self.cells_mut()[next]
        } else if cell.is_wide_continuation() {
            self.set_hyperlink(col - 1, None);
            &mut self.cells_mut()[usize::from(col - 1)]
        } else {
            return;
        };
        other.clear(*other.attrs());
    }

    pub fn write_contents(
        &self,
        contents: &mut String,
        start: u16,
        width: u16,
        wrapping: bool,
    ) {
        let mut prev_was_wide = false;

        let mut prev_col = start;
        for (col, cell) in self
            .cells()
            .enumerate()
            .skip(usize::from(start))
            .take(usize::from(width))
        {
            if prev_was_wide {
                prev_was_wide = false;
                continue;
            }
            prev_was_wide = cell.is_wide();

            // we limit the number of cols to a u16 (see Size)
            let col: u16 = col.try_into().unwrap();
            if cell.has_contents() {
                for _ in 0..(col - prev_col) {
                    contents.push(' ');
                }
                prev_col += col - prev_col;

                contents.push_str(cell.contents());
                prev_col += if cell.is_wide() { 2 } else { 1 };
            }
        }
        if prev_col == start && wrapping {
            contents.push('\n');
        }
    }

    pub fn write_copy_contents(&self, contents: &mut String, width: u16) {
        let mut tabs = self.tabs().iter().peekable();
        if tabs.peek().is_none() {
            self.write_contents(contents, 0, width, false);
            return;
        }
        let mut next_column = 0;
        for (column, cell) in (0..width).zip(self.cells.iter()) {
            if column < next_column || cell.is_wide_continuation() {
                continue;
            }
            if let Some((_, end)) = tabs.next_if(|(start, _)| *start == column) {
                if *end <= width && tab_reaches_standard_stop(column, *end) {
                    contents.extend(core::iter::repeat_n(' ', usize::from(column - next_column)));
                    contents.push('\t');
                    next_column = *end;
                    continue;
                }
            }
            if cell.has_contents() {
                contents.extend(core::iter::repeat_n(' ', usize::from(column - next_column)));
                contents.push_str(cell.contents());
                next_column = column + if cell.is_wide() { 2 } else { 1 };
            }
        }
    }

    pub fn write_contents_formatted(
        &self,
        contents: &mut String,
        start: u16,
        width: u16,
        row: u16,
        wrapping: bool,
        prev_pos: Option<crate::grid::Pos>,
        prev_attrs: Option<crate::attrs::Attrs>,
    ) -> (crate::grid::Pos, crate::attrs::Attrs) {
        let mut prev_was_wide = false;

        let mut prev_pos = prev_pos.unwrap_or_else(|| {
            if wrapping {
                crate::grid::Pos {
                    row: row - 1,
                    col: self.cols(),
                }
            } else {
                crate::grid::Pos { row, col: start }
            }
        });
        let mut prev_attrs = prev_attrs.unwrap_or_default();

        let first_cell = &self.cells[usize::from(start)];
        if wrapping && first_cell == &crate::cell::Cell::DEFAULT {
            let default_attrs = crate::attrs::Attrs::default();
            if prev_attrs != default_attrs {
                default_attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = default_attrs;
            }
            contents.push(' ');
            crate::term::Backspace.write_buf(contents);
            crate::term::EraseChar::new(1).write_buf(contents);
            prev_pos = crate::grid::Pos { row, col: 0 };
        }

        let mut erase: Option<(u16, &crate::attrs::Attrs)> = None;
        for (col, cell) in self
            .cells()
            .enumerate()
            .skip(usize::from(start))
            .take(usize::from(width))
        {
            if prev_was_wide {
                prev_was_wide = false;
                continue;
            }
            prev_was_wide = cell.is_wide();

            // we limit the number of cols to a u16 (see Size)
            let col: u16 = col.try_into().unwrap();
            let pos = crate::grid::Pos { row, col };

            if let Some((prev_col, attrs)) = erase {
                if cell.has_contents() || cell.attrs() != attrs {
                    let new_pos = crate::grid::Pos { row, col: prev_col };
                    if wrapping
                        && prev_pos.row + 1 == new_pos.row
                        && prev_pos.col >= self.cols()
                    {
                        if new_pos.col > 0 {
                            contents.push_str(
                                &" ".repeat(usize::from(new_pos.col)),
                            );
                        } else {
                            contents.push(' ');
                            crate::term::Backspace.write_buf(contents);
                        }
                    } else {
                        crate::term::MoveFromTo::new(prev_pos, new_pos)
                            .write_buf(contents);
                    }
                    prev_pos = new_pos;
                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }
                    crate::term::EraseChar::new(pos.col - prev_col)
                        .write_buf(contents);
                    erase = None;
                }
            }

            if *cell != crate::cell::Cell::DEFAULT {
                let attrs = cell.attrs();
                if cell.has_contents() {
                    if pos != prev_pos {
                        if !wrapping
                            || prev_pos.row + 1 != pos.row
                            || prev_pos.col
                                < self.cols() - u16::from(cell.is_wide())
                            || pos.col != 0
                        {
                            crate::term::MoveFromTo::new(prev_pos, pos)
                                .write_buf(contents);
                        }
                        prev_pos = pos;
                    }

                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }

                    prev_pos.col += if cell.is_wide() { 2 } else { 1 };
                    let cell_contents = cell.contents();
                    contents.push_str(cell_contents);
                } else if erase.is_none() {
                    erase = Some((pos.col, attrs));
                }
            }
        }
        if let Some((prev_col, attrs)) = erase {
            let new_pos = crate::grid::Pos { row, col: prev_col };
            if wrapping
                && prev_pos.row + 1 == new_pos.row
                && prev_pos.col >= self.cols()
            {
                if new_pos.col > 0 {
                    contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                } else {
                    contents.push(' ');
                    crate::term::Backspace.write_buf(contents);
                }
            } else {
                crate::term::MoveFromTo::new(prev_pos, new_pos)
                    .write_buf(contents);
            }
            prev_pos = new_pos;
            if &prev_attrs != attrs {
                attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *attrs;
            }
            crate::term::ClearRowForward.write_buf(contents);
        }

        (prev_pos, prev_attrs)
    }

    pub fn write_contents_formatted_basic(
        &self,
        writer: &mut impl alloc::fmt::Write,
        current_attrs: &mut crate::attrs::Attrs,
    ) -> alloc::fmt::Result {
        let mut prev_was_wide = false;
        let mut num_empty = 0;

        for cell in self.cells() {
            if core::mem::take(&mut prev_was_wide) {
                continue;
            }
            prev_was_wide = cell.is_wide();

            if *cell == crate::cell::Cell::DEFAULT {
                num_empty += 1;
                continue;
            }

            for _ in 0..core::mem::take(&mut num_empty) {
                writer.write_char(' ')?;
            }

            let new_attrs = *cell.attrs();
            new_attrs.write_escape_code_diff_fmt(writer, current_attrs)?;
            *current_attrs = new_attrs;
            if cell.has_contents() {
                writer.write_str(cell.contents())?;
            } else {
                writer.write_char(' ')?;
            }
        }
        Ok(())
    }

    // while it's true that most of the logic in this is identical to
    // write_contents_formatted, i can't figure out how to break out the
    // common parts without making things noticeably slower.
    pub fn write_contents_diff(
        &self,
        contents: &mut String,
        prev: &Self,
        start: u16,
        width: u16,
        row: u16,
        wrapping: bool,
        prev_wrapping: bool,
        mut prev_pos: crate::grid::Pos,
        mut prev_attrs: crate::attrs::Attrs,
    ) -> (crate::grid::Pos, crate::attrs::Attrs) {
        let mut prev_was_wide = false;

        let first_cell = &self.cells[usize::from(start)];
        let prev_first_cell = &prev.cells[usize::from(start)];
        if wrapping
            && !prev_wrapping
            && first_cell == prev_first_cell
            && prev_pos.row + 1 == row
            && prev_pos.col
                >= self.cols() - u16::from(prev_first_cell.is_wide())
        {
            let first_cell_attrs = first_cell.attrs();
            if &prev_attrs != first_cell_attrs {
                first_cell_attrs
                    .write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *first_cell_attrs;
            }
            let mut cell_contents = prev_first_cell.contents();
            let need_erase = if cell_contents.is_empty() {
                cell_contents = " ";
                true
            } else {
                false
            };
            contents.push_str(cell_contents);
            crate::term::Backspace.write_buf(contents);
            if prev_first_cell.is_wide() {
                crate::term::Backspace.write_buf(contents);
            }
            if need_erase {
                crate::term::EraseChar::new(1).write_buf(contents);
            }
            prev_pos = crate::grid::Pos { row, col: 0 };
        }

        let mut erase: Option<(u16, &crate::attrs::Attrs)> = None;
        for (col, (cell, prev_cell)) in self
            .cells()
            .zip(prev.cells())
            .enumerate()
            .skip(usize::from(start))
            .take(usize::from(width))
        {
            if prev_was_wide {
                prev_was_wide = false;
                continue;
            }
            prev_was_wide = cell.is_wide();

            // we limit the number of cols to a u16 (see Size)
            let col: u16 = col.try_into().unwrap();
            let pos = crate::grid::Pos { row, col };

            if let Some((prev_col, attrs)) = erase {
                if cell.has_contents() || cell.attrs() != attrs {
                    let new_pos = crate::grid::Pos { row, col: prev_col };
                    if wrapping
                        && prev_pos.row + 1 == new_pos.row
                        && prev_pos.col >= self.cols()
                    {
                        if new_pos.col > 0 {
                            contents.push_str(
                                &" ".repeat(usize::from(new_pos.col)),
                            );
                        } else {
                            contents.push(' ');
                            crate::term::Backspace.write_buf(contents);
                        }
                    } else {
                        crate::term::MoveFromTo::new(prev_pos, new_pos)
                            .write_buf(contents);
                    }
                    prev_pos = new_pos;
                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }
                    crate::term::EraseChar::new(pos.col - prev_col)
                        .write_buf(contents);
                    erase = None;
                }
            }

            if cell != prev_cell {
                let attrs = cell.attrs();
                if cell.has_contents() {
                    if pos != prev_pos {
                        if !wrapping
                            || prev_pos.row + 1 != pos.row
                            || prev_pos.col
                                < self.cols() - u16::from(cell.is_wide())
                            || pos.col != 0
                        {
                            crate::term::MoveFromTo::new(prev_pos, pos)
                                .write_buf(contents);
                        }
                        prev_pos = pos;
                    }

                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }

                    prev_pos.col += if cell.is_wide() { 2 } else { 1 };
                    contents.push_str(cell.contents());
                } else if erase.is_none() {
                    erase = Some((pos.col, attrs));
                }
            }
        }
        if let Some((prev_col, attrs)) = erase {
            let new_pos = crate::grid::Pos { row, col: prev_col };
            if wrapping
                && prev_pos.row + 1 == new_pos.row
                && prev_pos.col >= self.cols()
            {
                if new_pos.col > 0 {
                    contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                } else {
                    contents.push(' ');
                    crate::term::Backspace.write_buf(contents);
                }
            } else {
                crate::term::MoveFromTo::new(prev_pos, new_pos)
                    .write_buf(contents);
            }
            prev_pos = new_pos;
            if &prev_attrs != attrs {
                attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *attrs;
            }
            crate::term::ClearRowForward.write_buf(contents);
        }

        // if this row is going from wrapped to not wrapped, we need to erase
        // and redraw the last character to break wrapping. if this row is
        // wrapped, we need to redraw the last character without erasing it to
        // position the cursor after the end of the line correctly so that
        // drawing the next line can just start writing and be wrapped.
        if (!self.wrapped && prev.wrapped) || (!prev.wrapped && self.wrapped)
        {
            let end_pos = if self.cells[usize::from(self.cols() - 1)]
                .is_wide_continuation()
            {
                crate::grid::Pos {
                    row,
                    col: self.cols() - 2,
                }
            } else {
                crate::grid::Pos {
                    row,
                    col: self.cols() - 1,
                }
            };
            crate::term::MoveFromTo::new(prev_pos, end_pos)
                .write_buf(contents);
            prev_pos = end_pos;
            if !self.wrapped {
                crate::term::EraseChar::new(1).write_buf(contents);
            }
            let end_cell = &self.cells[usize::from(end_pos.col)];
            if end_cell.has_contents() {
                let attrs = end_cell.attrs();
                if &prev_attrs != attrs {
                    attrs.write_escape_code_diff(contents, &prev_attrs);
                    prev_attrs = *attrs;
                }
                contents.push_str(end_cell.contents());
                prev_pos.col += if end_cell.is_wide() { 2 } else { 1 };
            }
        }

        (prev_pos, prev_attrs)
    }
}

pub(crate) fn tab_reaches_standard_stop(start: u16, end: u16) -> bool {
    end - start == 8 - start % 8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forked_cells_detach_for_every_row_mutation() {
        let attrs = crate::attrs::Attrs::default();
        let mut row = Row::new(16);
        row.get_mut(0).unwrap().set('界', attrs);
        row.get_mut(1).unwrap().set_wide_continuation(true);
        row.tab(2, 8);
        row.get_mut(8).unwrap().set('X', attrs);
        row.set_hyperlink(8, Some(Arc::new("id=1;https://example.com".into())));
        let mut expected = String::new();
        row.write_copy_contents(&mut expected, 16);
        let edits: [fn(&mut Row); 10] = [
            |r| r.get_mut(8).unwrap().set('Y', crate::attrs::Attrs::default()),
            |r| r.clear(crate::attrs::Attrs::default()),
            Row::reset,
            |r| r.insert(1, 2),
            |r| r.remove(0..2),
            |r| r.erase(1, crate::attrs::Attrs::default()),
            |r| r.truncate(1),
            |r| r.grow(17, crate::Cell::new()),
            Row::trim,
            |r| r.clear_wide(1),
        ];
        for edit in edits {
            let mut fork = row.clone();
            assert!(Arc::ptr_eq(&fork.cells, &row.cells));
            edit(&mut fork);
            assert!(!Arc::ptr_eq(&fork.cells, &row.cells));
            let mut text = String::new();
            row.write_copy_contents(&mut text, 16);
            assert_eq!(text, expected);
            assert!(row.hyperlink(8).is_some());
            assert_eq!(row.tabs(), &[(2, 8)]);
            assert!(row.get(1).unwrap().is_wide_continuation());
        }
    }

    #[test]
    fn tab_identity_shifts_with_the_row_and_drops_when_overwritten() {
        let mut row = Row::new(16);
        let attrs = crate::attrs::Attrs::default();
        row.get_mut(0).unwrap().set('A', attrs);
        row.tab(1, 8);
        row.get_mut(8).unwrap().set('B', attrs);
        let copy_text = |row: &Row| {
            let mut text = String::new();
            row.write_copy_contents(&mut text, 16);
            text
        };
        assert_eq!(copy_text(&row), "A\tB");
        row.insert(0, 1);
        assert_eq!(copy_text(&row), " A       B");
        row.remove(0..1);
        assert_eq!(copy_text(&row), "A\tB");
        row.get_mut(4).unwrap().set('X', attrs);
        assert_eq!(copy_text(&row), "A   X   B");
    }

    // An orphaned wide cell (wide flag set, no continuation) in a
    // one-column row must not make Row::erase underflow when it derives the
    // logical last column as cols() - 2. Covers the Copilot review note on
    // the clear_wide OOB fix: clear_wide itself was hardened, but its caller
    // erase computed cols() - 2 == 1 - 2 from the captured `wide` value.
    #[test]
    fn erase_wide_cell_in_one_column_row_does_not_underflow() {
        let attrs = crate::attrs::Attrs::default();
        let mut row = Row::new(1);
        // A 2-wide char in the only column: a wide cell with no room for a
        // continuation cell.
        row.get_mut(0).unwrap().set('中', attrs);
        assert!(row.get(0).unwrap().is_wide());

        row.erase(0, attrs);

        let cell = row.get(0).unwrap();
        assert!(!cell.is_wide(), "erased cell must no longer be wide");
        assert!(!cell.has_contents(), "erased cell must be empty");
    }
}
