//! Measures how long the first 1,000 rows of a 10-million-row table take. Run it in release:
//! `cargo run --release -p dbcraft-postgres --example measure_first_rows`
//!
//! It needs `DBCRAFT_TEST_PG_URL` and about 1 GB free in the server. The table is temporary, so
//! it disappears with the session.
#[path = "../../dbcraft-schema/tests/common/full_speed.rs"]
mod full_speed;

use std::time::{Duration, Instant};

use dbcraft_core::{ConnectionConfig, DatabaseDriver, DatabaseSession, QueryOptions};
use dbcraft_postgres::PostgresDriver;

async fn run(session: &mut Box<dyn DatabaseSession>, sql: &str) {
    let options = QueryOptions {
        keep_open: Some(Duration::from_secs(60)),
        ..QueryOptions::default()
    };
    session.execute(sql, options).await.unwrap();
}

async fn measure(session: &mut Box<dyn DatabaseSession>, what: &str, sql: &str, runs: usize) {
    let mut samples = Vec::new();
    for _ in 0..runs {
        let start = Instant::now();
        run(session, sql).await;
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "{what}: median {:.2} ms ({:.2}-{:.2}, {runs} runs)",
        samples[runs / 2],
        samples[0],
        samples[runs - 1]
    );
}

#[tokio::main]
async fn main() {
    full_speed::ask_for_full_speed();
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("measure", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    let mut session = PostgresDriver::new().open_session(&config).await.unwrap();

    let create = "CREATE TEMP TABLE big AS SELECT g AS id, g * 0.25 AS price, \
         'user' || g AS name, now() AS created_at FROM generate_series(1, 10000000) g";
    run(&mut session, create).await;

    let select = "SELECT * FROM big";
    let with = "WITH b AS (SELECT * FROM big) SELECT * FROM b";
    measure(&mut session, "SELECT", select, 15).await;
    measure(&mut session, "WITH", with, 3).await;
    run(&mut session, "BEGIN").await;
    measure(&mut session, "SELECT inside BEGIN", select, 3).await;
    run(&mut session, "ROLLBACK").await;
}
