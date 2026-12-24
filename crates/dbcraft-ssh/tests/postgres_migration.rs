//! Runs the migrations of `dbcraft-postgres`, untouched, through an SSH tunnel. They need
//! `DBCRAFT_TEST_PG_URL`. Apart from the rest: they would change the same database at once.

extern crate self as dbcraft_postgres;

#[path = "postgres_live/driver.rs"]
mod driver;
#[path = "../../dbcraft-postgres/tests/migration_live.rs"]
mod migration_live;

pub use driver::PostgresDriver;
