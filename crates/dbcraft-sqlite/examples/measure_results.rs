//! Measures what a large result costs. Run it in release:
//! `cargo run --release -p dbcraft-sqlite --example measure_results`
//!
//! Memory is what the allocator holds for the result itself, so it does not depend on what the
//! operating system keeps cached.
#[path = "../../dbcraft-schema/tests/common/full_speed.rs"]
mod full_speed;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use dbcraft_core::{ConnectionConfig, DatabaseDriver, ExecutionOutcome, QueryOptions};
use dbcraft_sqlite::SqliteDriver;

struct Counting;
static HELD: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HELD.fetch_add(layout.size(), Ordering::Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Ten columns of the usual kinds: key, amounts, names, a repeated status, dates and NULLs.
fn rows_sql(rows: usize) -> String {
    format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {rows}) \
         SELECT i AS id, i * 7919 % 100003 AS customer_id, i % 50 AS quantity, \
         (i % 99991) * 0.25 AS price, 'Cliente ' || (i * 31 % 250000) AS name, \
         'user' || i || '@example.com' AS email, \
         CASE i % 4 WHEN 0 THEN 'pending' WHEN 1 THEN 'paid' WHEN 2 THEN 'shipped' \
         ELSE 'cancelled' END AS status, \
         date('2020-01-01', '+' || (i % 2000) || ' days') AS created_at, \
         CASE WHEN i % 5 = 0 THEN 'nota ' || i END AS note, i % 2 AS active FROM n"
    )
}

#[tokio::main]
async fn main() {
    full_speed::ask_for_full_speed();
    let config = ConnectionConfig::sqlite_memory("measure");
    let mut session = SqliteDriver::new().open_session(&config).await.unwrap();

    let options = QueryOptions {
        max_rows: 1_000_000,
        ..QueryOptions::default()
    };
    let before = HELD.load(Ordering::Relaxed);
    let start = Instant::now();
    let outcome = session.execute(&rows_sql(1_000_000), options).await;
    let elapsed = start.elapsed();
    let held = HELD.load(Ordering::Relaxed) - before;
    let ExecutionOutcome::Rows(rs) = outcome.unwrap() else {
        panic!("expected rows");
    };
    println!(
        "1,000,000 rows x {} columns: {:.1} MB, read in {:.2} s ({} rows)",
        rs.columns.len(),
        held as f64 / 1_048_576.0,
        elapsed.as_secs_f64(),
        rs.rows.len()
    );
    drop(rs);

    let mut samples: Vec<f64> = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        let sql = rows_sql(10_000_000);
        session
            .execute(&sql, QueryOptions::default())
            .await
            .unwrap();
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "first 1,000 rows of 10,000,000: median {:.2} ms ({:.2}-{:.2}, {} runs)",
        samples[7], samples[0], samples[14], 15
    );
}
