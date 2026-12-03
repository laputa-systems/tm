use crate::{attrs::Attrs, Color};
use std::collections::HashSet;

pub(crate) const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_CELLS: usize = 3 * 1024 * 1024;

pub(crate) struct AllocationBudget(usize);

impl AllocationBudget {
    pub(crate) fn new(limit: usize) -> Self {
        Self(limit)
    }

    pub(crate) fn charge(&mut self, bytes: usize) -> Option<()> {
        self.0 = self.0.checked_sub(bytes)?;
        Some(())
    }

    pub(crate) fn remaining(&self) -> usize {
        self.0
    }
}

pub(crate) struct RetainedBudget {
    allocation: AllocationBudget,
    seen: HashSet<usize>,
}

impl RetainedBudget {
    pub(crate) fn new(limit: usize) -> Self {
        Self { allocation: AllocationBudget::new(limit), seen: HashSet::new() }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.allocation.remaining()
    }

    pub(crate) fn charge(&mut self, bytes: usize) -> Option<()> {
        self.allocation.charge(bytes)
    }

    pub(crate) fn charge_shared<T>(&mut self, ptr: *const T, bytes: usize) -> Option<()> {
        let address = ptr.addr();
        if !self.seen.contains(&address) {
            self.charge(bytes)?;
            self.charge(4 * core::mem::size_of::<usize>())?;
            self.seen.insert(address);
        }
        Some(())
    }
}

pub(crate) struct Encoder<'a> {
    sink: &'a mut dyn FnMut(&[u8]) -> Option<()>,
    bytes: usize,
    cells: usize,
}

impl<'a> Encoder<'a> {
    pub(crate) fn new(sink: &'a mut dyn FnMut(&[u8]) -> Option<()>) -> Self {
        Self { sink, bytes: 0, cells: 0 }
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> Option<()> {
        if bytes.len() > MAX_BYTES - self.bytes {
            return None;
        }
        self.bytes += bytes.len();
        (self.sink)(bytes)
    }

    pub(crate) fn byte(&mut self, byte: u8) -> Option<()> {
        self.write(&[byte])
    }

    pub(crate) fn short(&mut self, value: u16) -> Option<()> {
        self.write(&value.to_le_bytes())
    }

    pub(crate) fn count(&mut self, value: usize) -> Option<()> {
        self.write(&u64::try_from(value).ok()?.to_le_bytes())
    }

    pub(crate) fn string(&mut self, string: &str) -> Option<()> {
        self.count(string.len())?;
        self.write(string.as_bytes())
    }

    pub(crate) fn cells(&mut self, count: usize) -> Option<()> {
        self.cells += count;
        (self.cells <= MAX_CELLS).then_some(())
    }

    pub(crate) fn attrs(&mut self, attrs: Attrs) -> Option<()> {
        self.color(attrs.fgcolor)?;
        self.color(attrs.bgcolor)?;
        self.byte(attrs.mode)
    }

    fn color(&mut self, color: Color) -> Option<()> {
        match color {
            Color::Default => self.byte(0),
            Color::Idx(index) => self.write(&[1, index]),
            Color::Rgb(r, g, b) => self.write(&[2, r, g, b]),
        }
    }
}

pub(crate) struct Decoder<'a> {
    bytes: &'a [u8],
    cells: usize,
    allocation: AllocationBudget,
}

impl<'a> Decoder<'a> {
    pub(crate) fn new(bytes: &'a [u8], limit: usize) -> Option<Self> {
        (bytes.len() <= MAX_BYTES).then_some(Self { bytes, cells: 0, allocation: AllocationBudget::new(limit) })
    }

    pub(crate) fn charge(&mut self, bytes: usize) -> Option<()> {
        self.allocation.charge(bytes)
    }

    pub(crate) fn require_scratch(&self, bytes: usize) -> Option<()> {
        (bytes <= self.allocation.remaining()).then_some(())
    }

    pub(crate) fn link(&mut self) -> Option<std::sync::Arc<String>> {
        let link = self.string()?;
        self.charge(link.len().checked_add(64)?)?;
        Some(std::sync::Arc::new(link.to_owned()))
    }

    pub(crate) fn rest(&self) -> &'a [u8] {
        self.bytes
    }

    pub(crate) fn read(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.bytes.split_at_checked(count)?;
        self.bytes = rest;
        Some(bytes)
    }

    pub(crate) fn byte(&mut self) -> Option<u8> {
        Some(self.read(1)?[0])
    }

    pub(crate) fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub(crate) fn short(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.read(2)?.try_into().ok()?))
    }

    pub(crate) fn count(&mut self) -> Option<usize> {
        usize::try_from(u64::from_le_bytes(self.read(8)?.try_into().ok()?)).ok()
    }

    pub(crate) fn string(&mut self) -> Option<&'a str> {
        let len = self.count()?;
        core::str::from_utf8(self.read(len)?).ok()
    }

    pub(crate) fn cells(&mut self, count: usize) -> Option<()> {
        self.cells += count;
        if self.cells > MAX_CELLS || count > self.bytes.len() / 4 {
            return None;
        }
        self.charge(count * core::mem::size_of::<crate::Cell>())
    }

    pub(crate) fn attrs(&mut self) -> Option<Attrs> {
        let fgcolor = self.color()?;
        let bgcolor = self.color()?;
        let mode = self.byte()?;
        (mode & !0b11111 == 0 && mode & 3 != 3).then_some(Attrs { fgcolor, bgcolor, mode })
    }

    fn color(&mut self) -> Option<Color> {
        match self.byte()? {
            0 => Some(Color::Default),
            1 => Some(Color::Idx(self.byte()?)),
            2 => Some(Color::Rgb(self.byte()?, self.byte()?, self.byte()?)),
            _ => None,
        }
    }
}
