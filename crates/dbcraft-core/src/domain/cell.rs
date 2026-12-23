use std::fmt::{self, Write};

use crate::domain::value::DbValue;

/// A cell borrowed from the row store: reading it allocates nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CellRef<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Decimal(&'a str),
    Text(&'a str),
    Json(&'a str),
    Uuid(&'a str),
    DateTime(&'a str),
    Bytes(&'a [u8]),
    Array(ArrayRef<'a>),
}

/// Items of an array value, either still owned or encoded inside a block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ArrayRef<'a> {
    Items(&'a [DbValue]),
    Encoded(&'a [u8]),
}

impl<'a> From<&'a DbValue> for CellRef<'a> {
    fn from(value: &'a DbValue) -> Self {
        match value {
            DbValue::Null => CellRef::Null,
            DbValue::Bool(b) => CellRef::Bool(*b),
            DbValue::Int(i) => CellRef::Int(*i),
            DbValue::Float(f) => CellRef::Float(*f),
            DbValue::Decimal(s) => CellRef::Decimal(s),
            DbValue::Text(s) => CellRef::Text(s),
            DbValue::Json(s) => CellRef::Json(s),
            DbValue::Uuid(s) => CellRef::Uuid(s),
            DbValue::DateTime(s) => CellRef::DateTime(s),
            DbValue::Bytes(b) => CellRef::Bytes(b),
            DbValue::Array(items) => CellRef::Array(ArrayRef::Items(items)),
        }
    }
}

impl CellRef<'_> {
    pub fn is_null(&self) -> bool {
        matches!(self, CellRef::Null)
    }

    pub fn is_number(&self) -> bool {
        matches!(
            self,
            CellRef::Int(_) | CellRef::Float(_) | CellRef::Decimal(_)
        )
    }

    pub fn to_value(&self) -> DbValue {
        match *self {
            CellRef::Null => DbValue::Null,
            CellRef::Bool(b) => DbValue::Bool(b),
            CellRef::Int(i) => DbValue::Int(i),
            CellRef::Float(f) => DbValue::Float(f),
            CellRef::Decimal(s) => DbValue::Decimal(s.to_string()),
            CellRef::Text(s) => DbValue::Text(s.to_string()),
            CellRef::Json(s) => DbValue::Json(s.to_string()),
            CellRef::Uuid(s) => DbValue::Uuid(s.to_string()),
            CellRef::DateTime(s) => DbValue::DateTime(s.to_string()),
            CellRef::Bytes(b) => DbValue::Bytes(b.to_vec()),
            CellRef::Array(ArrayRef::Items(items)) => DbValue::Array(items.to_vec()),
            CellRef::Array(ArrayRef::Encoded(raw)) => {
                DbValue::Array(crate::domain::rows::decode_items(raw))
            }
        }
    }

    /// Writes the text shown for the cell. Large binaries are summarized.
    pub fn write_to(&self, out: &mut impl Write) -> fmt::Result {
        match *self {
            CellRef::Null => out.write_str("NULL"),
            CellRef::Bool(b) => write!(out, "{b}"),
            CellRef::Int(i) => write!(out, "{i}"),
            CellRef::Float(f) => write!(out, "{f}"),
            CellRef::Decimal(s)
            | CellRef::Text(s)
            | CellRef::Json(s)
            | CellRef::Uuid(s)
            | CellRef::DateTime(s) => out.write_str(s),
            CellRef::Bytes(bytes) if bytes.len() <= 16 => {
                out.write_str("0x")?;
                write_hex(bytes, out)
            }
            CellRef::Bytes(bytes) => {
                out.write_str("0x")?;
                write_hex(&bytes[..8], out)?;
                write!(out, "… ({} bytes)", bytes.len())
            }
            CellRef::Array(ArrayRef::Items(items)) => write_items(items, out),
            CellRef::Array(ArrayRef::Encoded(raw)) => {
                write_items(&crate::domain::rows::decode_items(raw), out)
            }
        }
    }

    /// Replaces `out` with a single line of at most `max_chars` characters, without ever
    /// copying the rest of a long value. Returns true when something was left out.
    pub fn write_line(&self, out: &mut String, max_chars: usize) -> bool {
        out.clear();
        let mut line = Line {
            out,
            left: max_chars,
            cut: false,
        };
        let _ = self.write_to(&mut line);
        line.cut
    }
}

/// Stops the formatter as soon as the line is full.
struct Line<'a> {
    out: &'a mut String,
    left: usize,
    cut: bool,
}

impl Write for Line<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for c in text.chars() {
            if self.left == 0 {
                self.cut = true;
                return Err(fmt::Error);
            }
            self.left -= 1;
            self.out
                .push(if matches!(c, '\r' | '\n') { ' ' } else { c });
        }
        Ok(())
    }
}

fn write_items(items: &[DbValue], out: &mut impl Write) -> fmt::Result {
    out.write_char('[')?;
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.write_str(", ")?;
        }
        // Dynamic dispatch: arrays nest, and each level would otherwise be another type.
        let mut text = String::new();
        CellRef::from(item).write_to(&mut text)?;
        out.write_str(&text)?;
    }
    out.write_char(']')
}

fn write_hex(bytes: &[u8], out: &mut impl Write) -> fmt::Result {
    bytes.iter().try_for_each(|b| write!(out, "{b:02x}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_by_characters_and_never_breaks() {
        let mut out = String::from("anterior");
        assert!(CellRef::Text("añ\nb c").write_line(&mut out, 4));
        assert_eq!(out, "añ b");
        assert!(!CellRef::Int(1234).write_line(&mut out, 4));
        assert_eq!(out, "1234");
    }

    #[test]
    fn nested_arrays_are_readable() {
        let value = DbValue::Array(vec![DbValue::Int(1), DbValue::Array(vec![DbValue::Null])]);
        assert_eq!(value.display_compact(), "[1, [NULL]]");
    }
}
