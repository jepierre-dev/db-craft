//! Runs the read-only tests of `dbcraft-postgres`, untouched, through an SSH tunnel. They need
//! `DBCRAFT_TEST_PG_URL`. Apart from the rest: they take turns on their own.

extern crate self as dbcraft_postgres;

#[path = "postgres_live/driver.rs"]
mod driver;
#[path = "../../dbcraft-postgres/tests/read_only_live.rs"]
mod read_only_live;

pub use driver::PostgresDriver;
