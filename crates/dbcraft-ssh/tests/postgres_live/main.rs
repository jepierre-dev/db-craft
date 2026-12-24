//! Runs the live tests of `dbcraft-postgres`, untouched, through an SSH tunnel. They need
//! `DBCRAFT_TEST_PG_URL`.

extern crate self as dbcraft_postgres;

mod driver;
#[path = "../../../dbcraft-postgres/tests/live.rs"]
mod live;
#[path = "../../../dbcraft-postgres/tests/live_paging.rs"]
mod live_paging;

pub use driver::PostgresDriver;
