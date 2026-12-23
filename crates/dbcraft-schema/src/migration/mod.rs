mod apply;
mod checks;
mod conversions;
mod dependents;
mod equivalence;
mod lookup;
mod planner;
mod postgres;
mod postgres_columns;
mod postgres_enums;
mod postgres_keys;
mod postgres_opaque;
mod postgres_statements;
mod reconcile;
mod rename_order;
mod sqlite;
mod sqlite_opaque;
mod sqlite_rebuild;

pub use apply::{apply_migration, Migration, MigrationResult};
pub use equivalence::{differences, Differences};
pub use planner::plan_migration;
pub use reconcile::reconcile;

/// Schema, or SQLite database, an object is in.
fn schema_of(object: lookup::Object<'_>) -> &str {
    use lookup::Object;
    match object {
        Object::Enum(e) => &e.name.schema,
        Object::Opaque(o) => &o.name.schema,
        Object::Table(t)
        | Object::Column(t, _)
        | Object::Constraint(t, _)
        | Object::Index(t, _) => &t.name.schema,
    }
}
