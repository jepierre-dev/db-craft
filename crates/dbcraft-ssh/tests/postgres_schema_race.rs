//! Runs the race tests of `dbcraft-postgres`, untouched, through an SSH tunnel. They need
//! `DBCRAFT_TEST_PG_URL`. Apart from the rest: they would change the same database at once.

extern crate self as dbcraft_postgres;

#[path = "postgres_live/driver.rs"]
mod driver;
#[path = "../../dbcraft-postgres/tests/schema_race_live.rs"]
mod schema_race_live;

pub use driver::PostgresDriver;
