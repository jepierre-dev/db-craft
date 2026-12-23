use crate::domain::cell::{ArrayRef, CellRef};
use crate::domain::value::DbValue;

/// Type of the values of a column, and tag of each value where types are mixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Kind {
    Null,
    Bool,
    Int,
    Float,
    Decimal,
    Text,
    Json,
    Uuid,
    DateTime,
    Bytes,
    Array,
    /// Each value carries its own tag. SQLite allows any type in any row.
    Mixed,
}

impl Kind {
    pub fn of(cell: &CellRef<'_>) -> Self {
        match cell {
            CellRef::Null => Kind::Null,
            CellRef::Bool(_) => Kind::Bool,
            CellRef::Int(_) => Kind::Int,
            CellRef::Float(_) => Kind::Float,
            CellRef::Decimal(_) => Kind::Decimal,
            CellRef::Text(_) => Kind::Text,
            CellRef::Json(_) => Kind::Json,
            CellRef::Uuid(_) => Kind::Uuid,
            CellRef::DateTime(_) => Kind::DateTime,
            CellRef::Bytes(_) => Kind::Bytes,
            CellRef::Array(_) => Kind::Array,
        }
    }

    /// Kinds whose values always take 64 bits before packing them.
    pub fn is_fixed(self) -> bool {
        matches!(self, Kind::Bool | Kind::Int | Kind::Float)
    }

    fn from_tag(tag: u8) -> Self {
        const ALL: [Kind; 11] = [
            Kind::Null,
            Kind::Bool,
            Kind::Int,
            Kind::Float,
            Kind::Decimal,
            Kind::Text,
            Kind::Json,
            Kind::Uuid,
            Kind::DateTime,
            Kind::Bytes,
            Kind::Array,
        ];
        ALL.get(tag as usize).copied().unwrap_or(Kind::Null)
    }
}

/// The 64 bits of a fixed value.
pub(super) fn fixed_bits(cell: &CellRef<'_>) -> i64 {
    match *cell {
        CellRef::Bool(b) => i64::from(b),
        CellRef::Int(i) => i,
        CellRef::Float(f) => f.to_bits() as i64,
        _ => 0,
    }
}

pub(super) fn from_bits<'a>(kind: Kind, bits: i64) -> CellRef<'a> {
    match kind {
        Kind::Bool => CellRef::Bool(bits != 0),
        Kind::Int => CellRef::Int(bits),
        Kind::Float => CellRef::Float(f64::from_bits(bits as u64)),
        _ => CellRef::Null,
    }
}

/// Appends the payload of a value, without its kind.
pub(super) fn write_payload(cell: &CellRef<'_>, out: &mut Vec<u8>) {
    match *cell {
        CellRef::Null => {}
        CellRef::Bool(_) | CellRef::Int(_) | CellRef::Float(_) => {
            out.extend_from_slice(&fixed_bits(cell).to_le_bytes());
        }
        CellRef::Decimal(s)
        | CellRef::Text(s)
        | CellRef::Json(s)
        | CellRef::Uuid(s)
        | CellRef::DateTime(s) => out.extend_from_slice(s.as_bytes()),
        CellRef::Bytes(b) => out.extend_from_slice(b),
        CellRef::Array(ArrayRef::Encoded(raw)) => out.extend_from_slice(raw),
        CellRef::Array(ArrayRef::Items(items)) => {
            for item in items {
                let start = out.len();
                out.extend_from_slice(&[0; 4]);
                write_tagged(&CellRef::from(item), out);
                let len = (out.len() - start - 4) as u32;
                out[start..start + 4].copy_from_slice(&len.to_le_bytes());
            }
        }
    }
}

pub(super) fn read_payload(kind: Kind, raw: &[u8]) -> CellRef<'_> {
    let text = || std::str::from_utf8(raw).unwrap_or_default();
    match kind {
        Kind::Null => CellRef::Null,
        Kind::Bool | Kind::Int | Kind::Float => {
            let bits = raw.try_into().map(i64::from_le_bytes).unwrap_or_default();
            from_bits(kind, bits)
        }
        Kind::Decimal => CellRef::Decimal(text()),
        Kind::Text => CellRef::Text(text()),
        Kind::Json => CellRef::Json(text()),
        Kind::Uuid => CellRef::Uuid(text()),
        Kind::DateTime => CellRef::DateTime(text()),
        Kind::Bytes => CellRef::Bytes(raw),
        Kind::Array => CellRef::Array(ArrayRef::Encoded(raw)),
        Kind::Mixed => match raw.split_first() {
            Some((tag, payload)) => read_payload(Kind::from_tag(*tag), payload),
            None => CellRef::Null,
        },
    }
}

pub(super) fn write_tagged(cell: &CellRef<'_>, out: &mut Vec<u8>) {
    out.push(Kind::of(cell) as u8);
    write_payload(cell, out);
}

/// Rebuilds the items of an array written by `write_payload`.
pub(crate) fn decode_items(mut raw: &[u8]) -> Vec<DbValue> {
    let mut items = Vec::new();
    while let Some((len, rest)) = raw.split_first_chunk::<4>() {
        let len = (u32::from_le_bytes(*len) as usize).min(rest.len());
        let (item, tail) = rest.split_at(len);
        items.push(read_payload(Kind::Mixed, item).to_value());
        raw = tail;
    }
    items
}
