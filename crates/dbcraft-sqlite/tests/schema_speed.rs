//! Prints how long it takes to work with 5,000 tables, in a temporary file:
//! `cargo test --release -p dbcraft-sqlite --test schema_speed -- --ignored --nocapture`
use std::time::Instant;

use dbcraft_core::{ConnectionConfig, DatabaseDriver};
use dbcraft_sqlite::SqliteDriver;

#[path = "../../dbcraft-schema/tests/common/full_speed.rs"]
mod full_speed;
#[path = "../../dbcraft-schema/tests/common/speed.rs"]
mod speed;

const MANY: usize = 5_000;

#[tokio::test]
#[ignore = "only measures"]
async fn reads_five_thousand_tables() {
    full_speed::ask_for_full_speed();
    let path = std::env::temp_dir().join(format!("dbcraft-speed-{}.db", std::process::id()));
    let mut config = ConnectionConfig::sqlite_memory("speed");
    config.database = path.to_string_lossy().into_owned();
    let mut statements = vec!["BEGIN".to_string()];
    for i in 1..=MANY {
        statements.push(format!(
            "CREATE TABLE t{i} (id INTEGER PRIMARY KEY AUTOINCREMENT,
                parent INTEGER REFERENCES t{} (id) ON DELETE CASCADE, code VARCHAR(20) NOT NULL UNIQUE,
                name TEXT NOT NULL, amount NUMERIC(12,2) DEFAULT 0, active BOOLEAN DEFAULT TRUE,
                notes TEXT, data TEXT, created TEXT DEFAULT CURRENT_TIMESTAMP, updated TEXT,
                CHECK (amount >= 0))",
            (i - 1).max(1)
        ));
        statements.push(format!("CREATE INDEX i{i} ON t{i} (name, created DESC)"));
    }
    statements.push("COMMIT".to_string());
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(&statements.join(";")).unwrap();
    let mut session = SqliteDriver::new().open_session(&config).await.unwrap();

    let queries = [
        "SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY name, type",
        "SELECT m.name, c.name FROM sqlite_master m JOIN pragma_table_xinfo(m.name) c
            WHERE m.type = 'table' ORDER BY m.name, c.cid",
    ];
    // The same queries that read the schema, but doing nothing with what they return.
    for sql in queries {
        let mut times = Vec::new();
        for _ in 0..9 {
            let start = Instant::now();
            let mut stmt = conn.prepare(sql).unwrap();
            let mut rows = stmt.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                std::hint::black_box(row.get_ref(1).unwrap());
            }
            times.push(start.elapsed());
        }
        println!("query alone: {}", speed::summary(times));
    }
    drop(conn);
    speed::measure_cache(session.as_mut(), MANY, "CREATE INDEX extra@ ON t1 (notes)").await;
    session.close().await.unwrap();
    std::fs::remove_file(&path).unwrap();
}
