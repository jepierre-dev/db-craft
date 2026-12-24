use std::collections::HashMap;

use crate::domain::cell::CellRef;
use crate::domain::rows::encoding::{
    fixed_bits, from_bits, read_payload, write_payload, write_tagged, Kind,
};

/// Repeated values (a status, a country...) are stored once if there are few of them.
const MAX_DICTIONARY: usize = 256;

/// Collects the values of a column until its block is sealed.
#[derive(Default)]
pub(super) struct ColumnBuilder {
    kind: Option<Kind>,
    nulls: Vec<bool>,
    bits: Vec<i64>,
    ends: Vec<u32>,
    data: Vec<u8>,
}

/// Where the values of a column are inside the bytes of its block.
#[derive(Debug, Clone)]
pub(super) struct ColumnLayout {
    kind: Kind,
    nulls_at: Option<usize>,
    values: Values,
}

#[derive(Debug, Clone)]
enum Values {
    /// Difference with `base`, in the fewest bytes that fit every row.
    Fixed {
        at: usize,
        width: usize,
        base: i64,
    },
    Variable(Texts),
    /// One byte per row pointing to a text.
    Dictionary {
        codes_at: usize,
        texts: Texts,
    },
}

/// Consecutive values and where each one ends.
#[derive(Debug, Clone)]
struct Texts {
    ends_at: usize,
    end_width: usize,
    data_at: usize,
}

impl ColumnBuilder {
    pub fn push(&mut self, cell: &CellRef<'_>) {
        let kind = Kind::of(cell);
        self.nulls.push(kind == Kind::Null);
        if kind != Kind::Null {
            match self.kind {
                None => self.start(kind),
                Some(current) if current != kind && current != Kind::Mixed => self.mix(),
                Some(_) => {}
            }
        }
        match self.kind {
            None => {}
            Some(k) if k.is_fixed() => self.bits.push(fixed_bits(cell)),
            Some(k) => {
                if k == Kind::Mixed {
                    write_tagged(cell, &mut self.data);
                } else {
                    write_payload(cell, &mut self.data);
                }
                self.ends.push(self.data.len() as u32);
            }
        }
    }

    pub fn size(&self) -> usize {
        self.data.len() + self.bits.len() * 8
    }

    /// Everything before the first value was NULL.
    fn start(&mut self, kind: Kind) {
        let before = self.nulls.len() - 1;
        self.kind = Some(kind);
        if kind.is_fixed() {
            self.bits.resize(before, 0);
        } else {
            self.ends.resize(before, 0);
        }
    }

    /// Rewrites what is stored so that every value carries its own type.
    fn mix(&mut self) {
        let old = std::mem::take(self);
        let kind = old.kind.unwrap_or(Kind::Null);
        self.kind = Some(Kind::Mixed);
        let mut start = 0;
        for row in 0..old.nulls.len() - 1 {
            let end = old.ends.get(row).map_or(0, |e| *e as usize);
            let cell = if old.nulls[row] {
                CellRef::Null
            } else if kind.is_fixed() {
                from_bits(kind, old.bits[row])
            } else {
                read_payload(kind, &old.data[start..end])
            };
            write_tagged(&cell, &mut self.data);
            self.ends.push(self.data.len() as u32);
            start = end;
        }
        self.nulls = old.nulls;
    }

    /// Appends the packed column to `out`.
    pub fn seal(self, out: &mut Vec<u8>) -> ColumnLayout {
        let nulls_at = self.nulls.contains(&true).then(|| {
            let at = out.len();
            for rows in self.nulls.chunks(8) {
                let byte = rows.iter().enumerate();
                out.push(byte.fold(0, |acc, (bit, null)| acc | (u8::from(*null) << bit)));
            }
            at
        });
        let kind = self.kind.unwrap_or(Kind::Null);
        let values = if kind == Kind::Null || kind.is_fixed() {
            self.seal_fixed(kind, out)
        } else {
            self.seal_texts(out)
        };
        ColumnLayout {
            kind,
            nulls_at,
            values,
        }
    }

    fn seal_fixed(&self, kind: Kind, out: &mut Vec<u8>) -> Values {
        let present = || {
            let rows = self.bits.iter().zip(&self.nulls);
            rows.filter(|(_, null)| !**null).map(|(bits, _)| *bits)
        };
        let (base, width) = match (kind, present().min(), present().max()) {
            (Kind::Float, ..) => (0, 8),
            (_, Some(min), Some(max)) => (min, bytes_for(max.wrapping_sub(min) as u64)),
            _ => (0, 0),
        };
        let at = out.len();
        for bits in &self.bits {
            out.extend_from_slice(&bits.wrapping_sub(base).to_le_bytes()[..width]);
        }
        Values::Fixed { at, width, base }
    }

    fn seal_texts(&self, out: &mut Vec<u8>) -> Values {
        if let Some((codes, texts)) = self.dictionary() {
            let codes_at = out.len();
            out.extend_from_slice(&codes);
            let mut ends = Vec::with_capacity(texts.len());
            let mut data = Vec::new();
            for text in texts {
                data.extend_from_slice(text);
                ends.push(data.len() as u32);
            }
            let texts = seal_ends(&ends, &data, out);
            return Values::Dictionary { codes_at, texts };
        }
        Values::Variable(seal_ends(&self.ends, &self.data, out))
    }

    /// Codes of every row and the distinct values, unless there are too many.
    fn dictionary(&self) -> Option<(Vec<u8>, Vec<&[u8]>)> {
        let mut known: HashMap<&[u8], u8> = HashMap::new();
        let mut texts = Vec::new();
        let mut codes = Vec::with_capacity(self.ends.len());
        let mut start = 0;
        for end in &self.ends {
            let text = &self.data[start..*end as usize];
            start = *end as usize;
            let code = match known.get(text) {
                Some(code) => *code,
                None if texts.len() == MAX_DICTIONARY => return None,
                None => {
                    let code = texts.len() as u8;
                    known.insert(text, code);
                    texts.push(text);
                    code
                }
            };
            codes.push(code);
        }
        // With hardly any repetition it would only add bytes.
        (texts.len() * 2 <= codes.len()).then_some((codes, texts))
    }
}

impl ColumnLayout {
    pub fn cell<'a>(&self, body: &'a [u8], row: usize) -> CellRef<'a> {
        let is_null = self
            .nulls_at
            .is_some_and(|at| body[at + row / 8] & (1 << (row % 8)) != 0);
        if is_null || self.kind == Kind::Null {
            return CellRef::Null;
        }
        match &self.values {
            Values::Fixed { at, width, base } => {
                let diff = read_uint(body, at + row * width, *width);
                from_bits(self.kind, base.wrapping_add(diff as i64))
            }
            Values::Variable(texts) => read_payload(self.kind, texts.get(body, row)),
            Values::Dictionary { codes_at, texts } => {
                let code = body[codes_at + row] as usize;
                read_payload(self.kind, texts.get(body, code))
            }
        }
    }
}

impl Texts {
    fn get<'a>(&self, body: &'a [u8], idx: usize) -> &'a [u8] {
        let end =
            |i: usize| read_uint(body, self.ends_at + i * self.end_width, self.end_width) as usize;
        let start = if idx == 0 { 0 } else { end(idx - 1) };
        &body[self.data_at + start..self.data_at + end(idx)]
    }
}

fn seal_ends(ends: &[u32], data: &[u8], out: &mut Vec<u8>) -> Texts {
    let end_width = if data.len() <= u16::MAX as usize {
        2
    } else {
        4
    };
    let ends_at = out.len();
    for end in ends {
        out.extend_from_slice(&end.to_le_bytes()[..end_width]);
    }
    let data_at = out.len();
    out.extend_from_slice(data);
    Texts {
        ends_at,
        end_width,
        data_at,
    }
}

fn bytes_for(range: u64) -> usize {
    match range {
        0 => 0,
        1..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFFFF_FFFF => 4,
        _ => 8,
    }
}

fn read_uint(body: &[u8], at: usize, width: usize) -> u64 {
    let mut raw = [0; 8];
    raw[..width].copy_from_slice(&body[at..at + width]);
    u64::from_le_bytes(raw)
}
