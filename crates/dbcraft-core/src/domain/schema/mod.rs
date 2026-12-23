//! Engine-neutral description of a database schema, shared by diagrams, schema comparison
//! and code completion. Pure data: reading it is the drivers' job.
mod constraint;
mod logical_type;
mod migration;
mod model;
mod object_id;
mod risk;
mod size;
mod table;

pub use constraint::{Constraint, ConstraintKind, ForeignKey, ReferentialAction};
pub use logical_type::LogicalType;
pub use migration::{
    DataCheck, DataProblem, DestructiveChange, MigrationError, MigrationOptions, MigrationPlan,
    MigrationReport, MigrationRequest, MigrationStep, StepPhase, SQLITE_OPENING,
};
pub use model::{EnumType, OpaqueKind, OpaqueObject, QualifiedName, SchemaModel};
pub use object_id::ObjectId;
pub use risk::Risk;
pub use table::{
    Column, ColumnType, GeneratedColumn, Identity, IdentityKind, Index, IndexKey, IndexPart, Table,
    TableOption,
};
