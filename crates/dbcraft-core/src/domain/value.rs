use serde::{Deserialize, Serialize};

/// Compact, precision-preserving cell value returned from queries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DbValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// Lossless string representation for NUMERIC/DECIMAL values.
    Decimal(String),
    Text(String),
    Json(String),
    Uuid(String),
    DateTime(String),
    Bytes(Vec<u8>),
    Array(Vec<DbValue>),
}

impl DbValue {
    pub fn is_null(&self) -> bool {
        matches!(self, DbValue::Null)
    }

    /// Formats the cell value concisely for grid display.
    pub fn display_compact(&self) -> String {
        match self {
            DbValue::Null => "NULL".to_string(),
            DbValue::Bool(b) => b.to_string(),
            DbValue::Int(i) => i.to_string(),
            DbValue::Float(f) => f.to_string(),
            DbValue::Decimal(s)
            | DbValue::Text(s)
            | DbValue::Json(s)
            | DbValue::Uuid(s)
            | DbValue::DateTime(s) => s.clone(),
            DbValue::Bytes(bytes) => {
                if bytes.len() <= 16 {
                    format!("0x{}", hex_encode(bytes))
                } else {
                    format!("0x{}… ({} bytes)", hex_encode(&bytes[..8]), bytes.len())
                }
            }
            DbValue::Array(items) => {
                let joined = items
                    .iter()
                    .map(DbValue::display_compact)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("[{joined}]")
            }
        }
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
