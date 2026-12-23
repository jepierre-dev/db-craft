use std::fmt;

use serde::{Deserialize, Serialize};

use super::{ObjectId, Table};
use crate::domain::EngineKind;

/// Complete structure of a database at one point in time.
///
/// Whatever does not fit `tables` and `enums` appears in `opaque`, so nothing found in the
/// database goes missing unnoticed. Owners, privileges, temporary objects and the engine's
/// internal objects are not part of the schema and are never read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaModel {
    pub engine: EngineKind,
    pub tables: Vec<Table>,
    pub enums: Vec<EnumType>,
    pub opaque: Vec<OpaqueObject>,
}

impl SchemaModel {
    pub fn empty(engine: EngineKind) -> Self {
        Self {
            engine,
            tables: Vec::new(),
            enums: Vec::new(),
            opaque: Vec::new(),
        }
    }

    pub fn table(&self, name: &QualifiedName) -> Option<&Table> {
        self.tables.iter().find(|t| &t.name == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct QualifiedName {
    /// PostgreSQL schema or SQLite database (`main`). Empty for objects outside any schema.
    pub schema: String,
    pub name: String,
}

impl QualifiedName {
    pub fn new(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            schema: schema.into(),
            name: name.into(),
        }
    }
}

impl fmt::Display for QualifiedName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.schema.is_empty() {
            f.write_str(&self.name)
        } else {
            write!(f, "{}.{}", self.schema, self.name)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumType {
    pub id: ObjectId,
    pub name: QualifiedName,
    pub values: Vec<String>,
    pub comment: Option<String>,
}

/// An object that is kept as text because the model does not describe its structure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpaqueObject {
    pub id: ObjectId,
    pub kind: OpaqueKind,
    pub name: QualifiedName,
    /// Table or view it belongs to, for triggers, policies, indexes and settings.
    pub parent: Option<QualifiedName>,
    /// A single statement that recreates it. `None` when the engine offers no way to obtain it.
    pub definition: Option<String>,
}

/// Declared in the order in which the objects can be created, unless one mentions another.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum OpaqueKind {
    Schema,
    Extension,
    /// Anything without a kind of its own. Holds the name the engine gives to it.
    Other(String),
    Sequence,
    /// Domains, composite types and ranges.
    Type,
    Function,
    Aggregate,
    /// A table with features that cannot be modeled.
    Table,
    PartitionedTable,
    Partition,
    ForeignTable,
    VirtualTable,
    View,
    MaterializedView,
    /// Constraint the model cannot describe, or belonging to a table that is itself opaque.
    Constraint,
    PartitionAttachment,
    Index,
    ForeignKey,
    Statistics,
    Rule,
    Trigger,
    Policy,
    /// A property of another object, such as its storage parameters or row-level security.
    Setting,
    Comment,
}

impl OpaqueKind {
    /// Whether dropping the object loses rows stored in it.
    pub fn holds_data(&self) -> bool {
        matches!(
            self,
            Self::Table | Self::PartitionedTable | Self::Partition | Self::VirtualTable
        )
    }

    /// Whether other tables and foreign keys can refer to it as a table.
    pub fn is_table_like(&self) -> bool {
        self.holds_data() || matches!(self, Self::ForeignTable)
    }
}
