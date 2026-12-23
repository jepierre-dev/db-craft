use serde::{Deserialize, Serialize};

use crate::domain::query::ColumnMeta;

/// Node categories for the lazy schema explorer tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ObjectKind {
    Database,
    Schema,
    Table,
    View,
    MaterializedView,
    Column,
    Index,
    ForeignKey,
    Function,
}

/// Hierarchical path identifying an object in a database.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObjectPath {
    pub kind: ObjectKind,
    pub segments: Vec<String>,
}

impl ObjectPath {
    pub fn new(kind: ObjectKind, segments: Vec<String>) -> Self {
        Self { kind, segments }
    }

    pub fn name(&self) -> &str {
        self.segments.last().map(String::as_str).unwrap_or("")
    }

    /// Formats a quoted SQL identifier path (e.g. `"public"."users"`).
    pub fn quoted(&self, quote: char) -> String {
        let escaped_quote = format!("{quote}{quote}");
        self.segments
            .iter()
            .map(|seg| format!("{quote}{}{quote}", seg.replace(quote, &escaped_quote)))
            .collect::<Vec<_>>()
            .join(".")
    }
}

/// A single item in the lazy-loaded database explorer tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataNode {
    pub path: ObjectPath,
    pub label: String,
    pub detail: Option<String>,
    pub has_children: bool,
}

/// Detailed structural information for a table or view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableDetails {
    pub path: ObjectPath,
    pub columns: Vec<ColumnMeta>,
    pub indexes: Vec<IndexMeta>,
    pub foreign_keys: Vec<ForeignKeyMeta>,
    pub estimated_rows: Option<i64>,
    pub ddl: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexMeta {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForeignKeyMeta {
    pub name: Option<String>,
    pub columns: Vec<String>,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
}
