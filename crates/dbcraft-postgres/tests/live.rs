//! Integration tests against a real PostgreSQL server. They are ignored by default; run them with:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test live -- --ignored`
//! Add `?sslmode=disable` if the server is remote and has no TLS.
use std::time::{Duration, Instant};

use dbcraft_core::{
    apply_row_edits, build_diff_sql, redact_sql_error, redact_sql_secrets, ConnectionConfig,
    DatabaseDriver, DatabaseSession, DbValue, EngineKind, ExecutionOutcome, GridChangeSet,
    ObjectKind, ObjectPath, QueryOptions, ResultSet, TxState,
};
use dbcraft_postgres::PostgresDriver;

fn config() -> ConnectionConfig {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut cfg = ConnectionConfig::postgres("live", "", 0, "", "", None);
    cfg.url = Some(url);
    cfg.move_url_password_to_secret();
    cfg
}

async fn open() -> Box<dyn DatabaseSession> {
    PostgresDriver::new().open_session(&config()).await.unwrap()
}

async fn run(session: &mut dyn DatabaseSession, sql: &str) {
    session.execute(sql, QueryOptions::default()).await.unwrap();
}

async fn rows(session: &mut dyn DatabaseSession, sql: &str) -> ResultSet {
    match session.execute(sql, QueryOptions::default()).await.unwrap() {
        ExecutionOutcome::Rows(rs) => rs,
        _ => panic!("expected rows"),
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn read_only_connections_cannot_be_switched_to_writable() {
    let mut cfg = config();
    cfg.read_only = true;
    let mut session = PostgresDriver::new().open_session(&cfg).await.unwrap();
    for sql in [
        "CREATE TABLE should_not_exist (id int)",
        "SET default_transaction_read_only = off",
        "BEGIN READ WRITE",
        "RESET ALL",
    ] {
        let result = session.execute(sql, QueryOptions::default()).await;
        assert!(result.is_err(), "{sql} was allowed");
    }
    assert_eq!(rows(session.as_mut(), "SELECT 1").await.rows.len(), 1);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn grid_edits_round_trip_hostile_values_whatever_the_string_settings() {
    let mut session = open().await;
    let s = session.as_mut();
    // Rejected by PostgreSQL 19+, which only supports standard strings.
    let _ = s
        .execute(
            "SET standard_conforming_strings = off",
            QueryOptions::default(),
        )
        .await;
    // Where it is accepted, the next statement is refused and puts it back.
    let _ = s.execute("SELECT 1", QueryOptions::default()).await;
    run(
        s,
        "CREATE TEMP TABLE edits (id int PRIMARY KEY, note text, raw bytea, price numeric)",
    )
    .await;
    run(
        s,
        "INSERT INTO edits VALUES (1, 'a', NULL, 1), (2, 'b', NULL, 2)",
    )
    .await;

    let hostile = r"\'; DELETE FROM edits; --";
    let mut rs = rows(s, "SELECT * FROM edits ORDER BY id").await;
    rs.columns[0].is_primary_key = true;
    let mut changes = GridChangeSet::default();
    changes.stage_update(0, 1, DbValue::Text(hostile.to_string()));
    changes.stage_update(0, 2, DbValue::Bytes(vec![0xDE, 0xAD]));
    changes.stage_update(0, 3, DbValue::Decimal("12.50".to_string()));
    let table = ObjectPath::new(ObjectKind::Table, vec!["edits".to_string()]);
    let sql = build_diff_sql(
        &table,
        &rs.columns,
        |row| rs.rows.row(row),
        &changes,
        '"',
        EngineKind::Postgres,
    );
    assert_eq!(apply_row_edits(s, &sql.unwrap()).await.unwrap(), 1);

    let after = rows(s, "SELECT * FROM edits ORDER BY id").await;
    assert_eq!(after.rows.len(), 2);
    assert_eq!(
        after.rows.value(0, 1).unwrap(),
        DbValue::Text(hostile.to_string())
    );
    assert_eq!(
        after.rows.value(0, 2).unwrap(),
        DbValue::Bytes(vec![0xDE, 0xAD])
    );
    assert_eq!(
        after.rows.value(0, 3).unwrap(),
        DbValue::Decimal("12.50".to_string())
    );
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_failed_grid_edit_rolls_everything_back() {
    let mut session = open().await;
    let s = session.as_mut();
    run(
        s,
        "CREATE TEMP TABLE atomic (id int PRIMARY KEY, v text NOT NULL)",
    )
    .await;
    run(s, "INSERT INTO atomic VALUES (1, 'a')").await;
    let edits = [
        "UPDATE atomic SET v = 'x' WHERE id = 1;".to_string(),
        "UPDATE atomic SET v = NULL WHERE id = 1;".to_string(),
    ];
    assert!(apply_row_edits(s, &edits).await.is_err());
    assert_eq!(s.tx_state(), TxState::Idle);
    let after = rows(s, "SELECT v FROM atomic").await;
    assert_eq!(
        after.rows.value(0, 0).unwrap(),
        DbValue::Text("a".to_string())
    );
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn connection_errors_name_the_cause() {
    let mut cfg = config();
    cfg.password = Some("wrong".to_string());
    let err = PostgresDriver::new()
        .test_connection(&cfg)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("usuario o contraseña incorrectos"),
        "{err}"
    );

    let mut cfg = ConnectionConfig::postgres("x", "127.0.0.1", 1, "db", "u", None);
    cfg.password = Some("x".to_string());
    let err = PostgresDriver::new()
        .test_connection(&cfg)
        .await
        .unwrap_err();
    assert!(
        err.to_string().len() > "Error de conexión: error connecting to server".len(),
        "{err}"
    );
    println!("{err}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_truncated_select_does_not_block_the_next_statement() {
    let mut session = open().await;
    let outcome = session
        .execute(
            "SELECT g, repeat('x', 200) FROM generate_series(1, 3000000) g",
            QueryOptions {
                max_rows: 100,
                ..QueryOptions::default()
            },
        )
        .await
        .unwrap();
    match outcome {
        ExecutionOutcome::Rows(rs) => assert!(rs.truncated && rs.rows.len() == 100),
        _ => panic!("expected rows"),
    }

    let start = Instant::now();
    session
        .execute("SELECT 1", QueryOptions::default())
        .await
        .unwrap();
    let elapsed = start.elapsed();
    println!("next statement took {elapsed:?}");
    assert!(elapsed < Duration::from_millis(500), "took {elapsed:?}");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn what_the_server_repeats_of_a_password_is_hidden() {
    let mut session = open().await;
    let mut repeated = 0;
    for value in [
        "'zq7clave",
        "zq7clave",
        "zq7clave-zq7otra",
        "\"zq7clave\"",
        "ZQ7clave",
        "7zq7clave",
        "'zq7'clave zq7otra'",
        "U&'zq7\\clave'",
        "E'zq7\\'clave",
        "$zq7clave",
        "zq7mi clave: zq7otra",
    ] {
        let sql = format!("ALTER ROLE nobody_dbcraft PASSWORD {value}");
        let result = session.execute(&sql, QueryOptions::default()).await;
        let error = result.expect_err("no such role").to_string();
        repeated += usize::from(error.to_lowercase().contains("zq7"));
        for saved in [redact_sql_secrets(&sql), redact_sql_error(&sql, &error)] {
            let lower = saved.to_lowercase();
            for piece in ["zq7", "7z", "clave", "otra"] {
                assert!(!lower.contains(piece), "{value}: {error} -> {saved}");
            }
        }
    }
    assert!(repeated >= 5, "only {repeated} errors repeated it");
}
