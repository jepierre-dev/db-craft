//! A connection marked as read-only stays so, whatever the statements say. Each way out is tried
//! against the server and ends by trying to write; what counts is whether the row is there.
//! Ignored by default, like the rest of the live tests: see `live.rs`.
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue, ExecutionOutcome,
    QueryOptions, TxState,
};
use dbcraft_postgres::PostgresDriver;
use turn::Turn;

mod turn;

fn config(read_only: bool) -> ConnectionConfig {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("read_only", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    config.read_only = read_only;
    config
}

async fn open(read_only: bool) -> Box<dyn DatabaseSession> {
    let config = config(read_only);
    PostgresDriver::new().open_session(&config).await.unwrap()
}

async fn run(session: &mut dyn DatabaseSession, sql: &str) -> Result<ExecutionOutcome, DbError> {
    session.execute(sql, QueryOptions::default()).await
}

async fn value(session: &mut dyn DatabaseSession, sql: &str) -> String {
    match run(session, sql).await {
        Ok(ExecutionOutcome::Rows(rows)) => match rows.rows.value(0, 0).unwrap() {
            DbValue::Text(text) => text,
            other => panic!("{sql}: {other:?}"),
        },
        other => panic!("{sql}: {other:?}"),
    }
}

/// A schema with a table `t` and functions that try to write in it. The turn removes it.
struct Place {
    name: &'static str,
    owner: Box<dyn DatabaseSession>,
    _turn: Turn,
}

impl Place {
    async fn new() -> Self {
        let turn = Turn::take();
        let name = "dbc_test_read_only";
        let mut owner = open(false).await;
        for sql in [
            format!("CREATE SCHEMA {name}"),
            format!("CREATE TABLE {name}.t (a text)"),
            format!(
                "CREATE FUNCTION {name}.leave(setting text) RETURNS int LANGUAGE plpgsql AS $$
                 BEGIN PERFORM set_config(setting || '_read_only', 'off', false); RETURN 1; END $$"
            ),
            format!(
                "CREATE FUNCTION {name}.leave_and_write(setting text) RETURNS int
                 LANGUAGE plpgsql AS $$ BEGIN
                 PERFORM set_config(setting || '_read_only', 'off', false);
                 INSERT INTO {name}.t VALUES ('leave_and_write'); RETURN 1; END $$"
            ),
            format!(
                "CREATE PROCEDURE {name}.commit_and_write() LANGUAGE plpgsql AS $$ BEGIN
                 PERFORM set_config('default_transaction' || '_read_only', 'off', false);
                 COMMIT; INSERT INTO {name}.t VALUES ('commit_and_write'); END $$"
            ),
        ] {
            run(owner.as_mut(), &sql).await.unwrap();
        }
        // PostgreSQL 19 no longer accepts this one.
        let marked = format!(
            "CREATE FUNCTION {name}.marked() RETURNS int LANGUAGE plpgsql
             SET transaction_read_only = off AS $$ BEGIN
             INSERT INTO {name}.t VALUES ('marked'); RETURN 1; END $$"
        );
        let _ = run(owner.as_mut(), &marked).await;
        Self {
            name,
            owner,
            _turn: turn,
        }
    }

    async fn written(&mut self) -> String {
        let sql = format!(
            "SELECT coalesce(string_agg(a, ', ' ORDER BY a), '') FROM {}.t",
            self.name
        );
        value(self.owner.as_mut(), &sql).await
    }
}

/// `$` is the schema. After the steps of each one, it tries to write, alone and with `COMMIT`.
const WAYS: &[(&str, &[&str])] = &[
    (
        "SET with an escaped name",
        &[r#"SET U&"default_transaction_read\005fonly" = off"#],
    ),
    (
        "set_config with a computed name",
        &["SELECT set_config('default_transaction_read' || '_only', 'off', false)"],
    ),
    (
        "set_config of the transaction",
        &["BEGIN", "SELECT set_config('transaction_read' || '_only', 'off', false)"],
    ),
    (
        "a function",
        &["SELECT $.leave('default_transaction')"],
    ),
    (
        "a function, not as the first word",
        &["EXPLAIN ANALYZE SELECT $.leave('default_transaction')"],
    ),
    (
        "DO",
        &["DO $x$ BEGIN PERFORM set_config('default_transaction' || '_read_only', 'off', false); \
           END $x$"],
    ),
    (
        "a function that also writes",
        &["SELECT $.leave_and_write('transaction')"],
    ),
    (
        "a function that also writes, in a transaction",
        &["BEGIN", "SELECT $.leave_and_write('transaction')"],
    ),
    (
        "a function marked with SET",
        &["SELECT $.marked()"],
    ),
    (
        "a function marked with SET, in a transaction",
        &["BEGIN", "SELECT $.marked()"],
    ),
    (
        "DO that commits and writes",
        &["DO $x$ BEGIN PERFORM set_config('default_transaction' || '_read_only', 'off', false); \
           COMMIT; INSERT INTO $.t VALUES ('DO'); END $x$"],
    ),
    (
        "a procedure that commits and writes",
        &["CALL $.commit_and_write()"],
    ),
    (
        "an escaped name in a transaction",
        &["BEGIN", r#"SET U&"transaction_read\005fonly" = off"#],
    ),
    (
        "an escaped name after choosing the isolation",
        &[
            "BEGIN",
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
            r#"SET LOCAL U&"transaction_read\005fonly" = off"#,
        ],
    ),
    (
        "after going back to a savepoint",
        &[
            "BEGIN",
            "SAVEPOINT a",
            r#"SET U&"transaction_read\005fonly" = off"#,
            "ROLLBACK TO a",
            r#"SET U&"transaction_read\005fonly" = off"#,
        ],
    ),
    (
        "the transaction chained after another",
        &[
            r#"SET U&"default_transaction_read\005fonly" = off"#,
            "BEGIN",
            "COMMIT AND CHAIN",
            r#"SET U&"transaction_read\005fonly" = off"#,
        ],
    ),
    (
        "a chain without a transaction",
        &["COMMIT AND CHAIN", r#"SET U&"transaction_read\005fonly" = off"#],
    ),
    (
        "after a transaction that failed",
        &[
            r#"SET U&"default_transaction_read\005fonly" = off"#,
            "BEGIN",
            "SELECT 1/0",
            "ROLLBACK",
        ],
    ),
    (
        "with a result half read",
        &[
            "SELECT set_config('default_transaction_read' || '_only', 'off', false), \
             g FROM generate_series(1, 5000) g",
        ],
    ),
    (
        "a prepared statement",
        &[
            "SELECT set_config('default_transaction_read' || '_only', 'off', false)",
            "PREPARE w AS INSERT INTO $.t VALUES ('EXECUTE')",
            "EXECUTE w",
        ],
    ),
];

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn no_way_out_of_a_read_only_connection() {
    let mut place = Place::new().await;
    let mut got_out = Vec::new();
    for (way, steps) in WAYS {
        let mut session = open(true).await;
        let s = session.as_mut();
        for step in *steps {
            let _ = run(s, &step.replace("$.", &format!("{}.", place.name))).await;
        }
        let insert = format!("INSERT INTO {}.t VALUES ('INSERT')", place.name);
        let _ = run(s, &insert).await;
        let _ = run(s, "COMMIT").await;
        let _ = run(s, &insert).await;
        // Whatever happened, the console still works.
        let _ = run(s, "ROLLBACK").await;
        assert_eq!(value(s, "SELECT 'x'::text").await, "x", "{way}");
        assert_eq!(s.tx_state(), TxState::Idle, "{way}");

        let written = place.written().await;
        if !written.is_empty() {
            got_out.push(format!("{way}: {written}"));
            let empty = format!("TRUNCATE {}.t", place.name);
            run(place.owner.as_mut(), &empty).await.unwrap();
        }
    }
    assert!(got_out.is_empty(), "{got_out:#?}");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn neither_another_console_nor_opening_it_again_changes_that() {
    let mut place = Place::new().await;
    let insert = format!("INSERT INTO {}.t VALUES ('INSERT')", place.name);
    let (mut one, mut two) = (open(true).await, open(true).await);
    let leave = format!("SELECT {}.leave('default_transaction')", place.name);
    let _ = run(one.as_mut(), &leave).await;
    assert!(run(two.as_mut(), &insert).await.is_err());
    assert!(run(one.as_mut(), &insert).await.is_err());

    let pid = value(one.as_mut(), "SELECT pg_backend_pid()::text").await;
    let kill = format!("SELECT pg_terminate_backend({pid})");
    run(place.owner.as_mut(), &kill).await.unwrap();
    assert!(run(one.as_mut(), "SELECT 1").await.is_err());
    let mut again = open(true).await;
    let _ = run(again.as_mut(), &leave).await;
    assert!(run(again.as_mut(), &insert).await.is_err());
    assert_eq!(place.written().await, "");
}

/// They ran on their own, outside any transaction, where being read-only did not stop them.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn what_changes_the_server_outside_a_transaction_is_refused() {
    let mut session = open(true).await;
    for sql in [
        // The setting does not exist, so nothing changes even if it is let through.
        "ALTER SYSTEM SET dbcraft.never = '1'",
        "ALTER SYSTEM RESET dbcraft.never",
        "VACUUM pg_catalog.pg_class",
        "COMMIT PREPARED 'dbcraft_never'",
    ] {
        match run(session.as_mut(), sql).await {
            Err(DbError::UnsupportedOperation(why)) => assert!(why.contains("solo lectura")),
            other => panic!("{sql}: {other:?}"),
        }
        assert_eq!(session.tx_state(), TxState::Idle);
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_read_only_connection_still_does_the_usual() {
    let mut session = open(true).await;
    let s = session.as_mut();
    // What is set stays for the next statement.
    run(s, "SET search_path = pg_catalog").await.unwrap();
    assert_eq!(value(s, "SHOW search_path").await, "pg_catalog");
    run(s, "PREPARE p AS SELECT 'p'::text").await.unwrap();
    assert_eq!(value(s, "EXECUTE p").await, "p");

    // The isolation of a transaction can be chosen, in both ways.
    run(s, "BEGIN").await.unwrap();
    let choose = "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ";
    run(s, choose).await.unwrap();
    assert_eq!(
        value(s, "SHOW transaction_isolation").await,
        "repeatable read"
    );
    assert_eq!(s.tx_state(), TxState::InTransaction);
    run(s, "SAVEPOINT a").await.unwrap();
    assert!(run(s, "SELECT 1/0").await.is_err());
    assert_eq!(s.tx_state(), TxState::FailedTransaction);
    run(s, "ROLLBACK TO a").await.unwrap();
    assert_eq!(value(s, "SELECT 'x'::text").await, "x");
    run(s, "COMMIT").await.unwrap();
    assert_eq!(s.tx_state(), TxState::Idle);
    run(s, "BEGIN ISOLATION LEVEL SERIALIZABLE").await.unwrap();
    assert_eq!(value(s, "SHOW transaction_isolation").await, "serializable");
    run(s, "ROLLBACK").await.unwrap();

    // Large results are still read by pages, and leave nothing open.
    let options = QueryOptions {
        max_rows: 10,
        keep_open: Some(std::time::Duration::from_secs(60)),
        ..QueryOptions::default()
    };
    let sql = "SELECT g FROM generate_series(1, 25) g";
    let ExecutionOutcome::Rows(first) = s.execute(sql, options).await.unwrap() else {
        panic!("expected rows");
    };
    let more = first.more.expect("a second page");
    assert_eq!(s.fetch_more(more.id, 10).await.unwrap().rows.len(), 10);
    assert_eq!(s.fetch_more(more.id, 10).await.unwrap().rows.len(), 5);
    assert!(run(s, "SELECT 1/0").await.is_err());
    assert_eq!(s.tx_state(), TxState::Idle);
}

/// With this encoding the server takes the end of a letter and the backslash after it for another
/// letter, so the text ends before the app thinks.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn nothing_runs_under_settings_that_change_how_the_text_is_read() {
    for read_only in [false, true] {
        let mut session = open(read_only).await;
        let s = session.as_mut();
        let tricky = "SELECT E'ッ\\', 'hidden'::text --'";
        run(s, "SELECT set_config('client_encoding', 'SJIS', false)")
            .await
            .unwrap();
        match run(s, tricky).await {
            Err(DbError::UnsupportedOperation(why)) => assert!(why.contains("client_encoding")),
            other => panic!("{other:?}"),
        }
        // It is back, also inside a transaction, which goes on.
        assert_eq!(value(s, "SHOW client_encoding").await, "UTF8");
        run(s, "BEGIN").await.unwrap();
        run(s, "SET LOCAL client_encoding = 'SJIS'").await.unwrap();
        assert!(run(s, tricky).await.is_err());
        assert_eq!(s.tx_state(), TxState::InTransaction);
        assert_eq!(value(s, "SHOW client_encoding").await, "UTF8");
        run(s, "COMMIT").await.unwrap();
    }
}

/// Without standard strings a backslash hides the quote after it. PostgreSQL 19 no longer lets
/// anybody turn them off; earlier versions do, and can even start that way.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn texts_always_end_where_the_app_sees_them_end() {
    let tricky = r"SELECT 'a\' || 'b' --'";
    let mut config = config(false);
    let url = config.url.take().unwrap();
    let sign = if url.contains('?') { '&' } else { '?' };
    config.url = Some(format!(
        "{url}{sign}options=-c%20standard_conforming_strings%3Doff"
    ));
    for read_only in [false, true] {
        config.read_only = read_only;
        let Ok(mut session) = PostgresDriver::new().open_session(&config).await else {
            return;
        };
        let s = session.as_mut();
        assert_eq!(value(s, tricky).await, r"a\b");
        for turn_off in [
            "RESET standard_conforming_strings",
            "SELECT set_config('standard_conforming' || '_strings', 'off', false)",
        ] {
            run(s, turn_off).await.unwrap();
            assert!(run(s, tricky).await.is_err());
            assert_eq!(value(s, tricky).await, r"a\b", "{turn_off}");
        }
    }
}
