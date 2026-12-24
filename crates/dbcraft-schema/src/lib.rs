//! Pure operations on a `SchemaModel`: checking it, turning it into DDL, converting it between
//! engines and comparing two of them. It never touches a database.
mod convert;
mod ddl;
mod diff;
mod enum_names;
mod migration;
mod rename;
mod scope;
mod sql_text;
mod validate;

pub use convert::{convert, native_type, Conversion};
pub use ddl::{generate_ddl, DdlScript};
pub use diff::{diff, Action, Change, ColumnAspect, Risk, SchemaDiff};
pub use enum_names::{mentions_type, rename_enum, type_name};
pub use migration::{
    apply_migration, differences, plan_migration, reconcile, Differences, Migration,
    MigrationResult,
};
pub use rename::{rename_column, rename_table};
pub use validate::{validate, Problem, Severity};
