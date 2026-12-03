use super::{params, Parser, State, MAX_INTERMEDIATES, MAX_OSC_PARAMS};

const MAX_OSC_BYTES: usize = 32 * 1024 * 1024;

impl<const N: usize> Parser<N> {
    /// Capacity of the heap buffer used for an incomplete OSC.
    pub fn continuation_capacity(&self) -> usize {
        self.osc_raw.capacity()
    }

    /// Encodes continuation fields for the pinned vte 0.15 checkpoint schema.
    /// Returns false without writing if the OSC payload exceeds its bound.
    pub fn encode_continuation(&self, out: &mut Vec<u8>) -> bool {
        self.write_continuation(&mut |bytes| {
            out.extend_from_slice(bytes);
            Some(())
        }).is_some()
    }

    /// Writes continuation fields without allocating an encoded copy.
    pub fn write_continuation(&self, write: &mut dyn FnMut(&[u8]) -> Option<()>) -> Option<()> {
        if self.osc_raw.len() > MAX_OSC_BYTES {
            return None;
        }
        write(&[self.state as u8, u8::from(self.ignoring), self.intermediate_idx as u8])?;
        write(&self.intermediates[..self.intermediate_idx])?;
        write(&self.param.to_le_bytes())?;
        write(&[self.params.len() as u8, self.params.open_subparams()])?;
        for group in &self.params {
            write(&[group.len() as u8])?;
            for &param in group {
                write(&param.to_le_bytes())?;
            }
        }
        write(&(self.osc_raw.len() as u32).to_le_bytes())?;
        write(&self.osc_raw)?;
        write(&[self.osc_num_params as u8])?;
        for &(_, end) in &self.osc_params[..self.osc_num_params] {
            write(&(end as u32).to_le_bytes())?;
        }
        write(&[self.partial_utf8_len as u8])?;
        write(&self.partial_utf8[..self.partial_utf8_len])
    }

    /// Decodes a continuation, consuming its fields only on success.
    /// Invalid tags, counts and offsets are rejected before restoring state.
    pub fn decode_continuation(input: &mut &[u8]) -> Option<Self> {
        let mut bytes = Reader(input);
        let state = match bytes.byte()? {
            0 => State::CsiEntry,
            1 => State::CsiIgnore,
            2 => State::CsiIntermediate,
            3 => State::CsiParam,
            4 => State::DcsEntry,
            5 => State::DcsIgnore,
            6 => State::DcsIntermediate,
            7 => State::DcsParam,
            8 => State::DcsPassthrough,
            9 => State::Escape,
            10 => State::EscapeIntermediate,
            11 => State::OscString,
            12 => State::SosPmApcString,
            13 => State::Ground,
            _ => return None,
        };
        let ignoring = match bytes.byte()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        let intermediate_idx = usize::from(bytes.byte()?);
        if intermediate_idx > MAX_INTERMEDIATES {
            return None;
        }
        let mut intermediates = [0; MAX_INTERMEDIATES];
        intermediates[..intermediate_idx].copy_from_slice(bytes.take(intermediate_idx)?);
        let param = u16::from_le_bytes(bytes.array()?);
        let count = usize::from(bytes.byte()?);
        let open = usize::from(bytes.byte()?);
        if count > params::MAX_PARAMS || open > count {
            return None;
        }
        let mut params = params::Params::default();
        while params.len() < count {
            let group = usize::from(bytes.byte()?);
            let remaining = count - params.len();
            if group == 0 || group > remaining || (group == remaining && open != 0 && open != group) {
                return None;
            }
            let closed = group != remaining || open == 0;
            for i in 0..group {
                let number = u16::from_le_bytes(bytes.array()?);
                if closed && i + 1 == group {
                    params.push(number);
                } else {
                    params.extend(number);
                }
            }
        }
        let osc_len = bytes.count()?;
        if osc_len > MAX_OSC_BYTES || (osc_len != 0 && state != State::OscString) {
            return None;
        }
        let osc_raw = bytes.take(osc_len)?;
        let osc_num_params = usize::from(bytes.byte()?);
        if osc_num_params > MAX_OSC_PARAMS || (osc_num_params != 0 && state != State::OscString) {
            return None;
        }
        let mut osc_params = [(0, 0); MAX_OSC_PARAMS];
        let mut previous = 0;
        for span in &mut osc_params[..osc_num_params] {
            let end = bytes.count()?;
            if end < previous || end > osc_len {
                return None;
            }
            *span = (previous, end);
            previous = end;
        }
        let partial_utf8_len = usize::from(bytes.byte()?);
        if partial_utf8_len > 3 || (partial_utf8_len != 0 && state != State::Ground) {
            return None;
        }
        let mut partial_utf8 = [0; 4];
        let incomplete = bytes.take(partial_utf8_len)?;
        if !incomplete.is_empty()
            && !matches!(core::str::from_utf8(incomplete), Err(err) if err.error_len().is_none() && err.valid_up_to() == 0)
        {
            return None;
        }
        partial_utf8[..partial_utf8_len].copy_from_slice(incomplete);
        *input = bytes.0;
        Some(Self {
            state,
            intermediates,
            intermediate_idx,
            params,
            param,
            osc_raw: osc_raw.to_vec(),
            osc_limit: None,
            osc_overflow: false,
            osc_params,
            osc_num_params,
            ignoring,
            partial_utf8,
            partial_utf8_len,
        })
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(part)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }

    fn count(&mut self) -> Option<usize> {
        usize::try_from(u32::from_le_bytes(self.array()?)).ok()
    }
}
