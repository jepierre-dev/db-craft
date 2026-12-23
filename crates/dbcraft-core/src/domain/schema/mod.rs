//! Engine-neutral description of a database schema, shared by diagrams, schema comparison
//! and code completion. Pure data: reading it is the drivers' job.
mod constraint;
mod logical_type;
mod model;
mod object_id;
mod table;

pub use constraint::{Constraint, ConstraintKind, ForeignKey, ReferentialAction};
pub use logical_type::LogicalType;
pub use model::{EnumType, OpaqueKind, OpaqueObject, QualifiedName, SchemaModel};
pub use object_id::ObjectId;
pub use table::{
    Column, ColumnType, GeneratedColumn, Identity, IdentityKind, Index, IndexKey, IndexPart, Table,
    TableOption,
};
