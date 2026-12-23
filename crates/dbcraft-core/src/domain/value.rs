use serde::{Deserialize, Serialize};

use crate::domain::cell::CellRef;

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
        let mut out = String::new();
        let _ = CellRef::from(self).write_to(&mut out);
        out
    }
}
