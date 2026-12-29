//! What a change really does, however it is written, against what is approved and told:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test approved_write_count_live -- --ignored`
use std::sync::Arc;

use dbcraft_core::{DatabaseDriver, DbError, Foresight, WriteError, WriteLimits};
use dbcraft_postgres::PostgresDriver;
use turn::Turn;
use writer::{approve, config, undone, Asked, Other, Outcome, LIMITS};

mod turn;
mod writer;

const COUNT: &str = "SELECT count(*)::text FROM dbc_test_write.big";

async fn write(sql: &str, max_rows: Option<u64>) -> Outcome {
    let limits = WriteLimits { max_rows, ..LIMITS };
    let writer = PostgresDriver::new().open_writer(&config()).await.unwrap();
    let yes = Arc::new(Asked(|| Ok(())));
    writer.write(approve(sql, limits), yes).await
}

/// `p`, with three rows, and `big`, with a hundred that point to the first one.
async fn tables(more: &[&str]) -> Other {
    let mut other = Other::with_tables().await;
    for sql in [
        "ALTER TABLE dbc_test_write.p ADD PRIMARY KEY (id)",
        "CREATE TABLE dbc_test_write.big (id int, a text, p int DEFAULT 1)",
        "INSERT INTO dbc_test_write.big SELECT i, 'v' || i FROM generate_series(1, 100) i",
    ] {
        other.run(sql).await;
    }
    for sql in more {
        other.run(sql).await;
    }
    other
}

fn too_many(outcome: Outcome) -> u64 {
    match outcome {
        Err(WriteError::TooManyRows { affected, .. }) => affected,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn every_row_counts_whoever_changes_it() {
    const KEY: &str =
        "ALTER TABLE dbc_test_write.big ADD FOREIGN KEY (p) REFERENCES dbc_test_write.p";
    let cascade = format!("{KEY} ON DELETE CASCADE");
    let set_null = format!("{KEY} ON DELETE SET NULL");
    let trigger = "CREATE FUNCTION dbc_test_write.f() RETURNS trigger LANGUAGE plpgsql AS
         $$BEGIN DELETE FROM dbc_test_write.big; RETURN NULL; END$$";
    let delete = "DELETE FROM dbc_test_write.p WHERE id = 1";
    let update = "UPDATE dbc_test_write.p SET a = 'w' WHERE id = 1";
    for (more, sql, own, elsewhere) in [
        (vec![cascade.as_str()], delete, 1, 100),
        (vec![set_null.as_str()], delete, 1, 100),
        (
            vec![
                trigger,
                "CREATE TRIGGER t AFTER UPDATE ON dbc_test_write.p EXECUTE FUNCTION dbc_test_write.f()",
            ],
            update,
            1,
            100,
        ),
        // It does not run until the end.
        (
            vec![
                trigger,
                "CREATE CONSTRAINT TRIGGER t AFTER UPDATE ON dbc_test_write.p DEFERRABLE INITIALLY
                 DEFERRED FOR EACH ROW EXECUTE FUNCTION dbc_test_write.f()",
            ],
            update,
            1,
            100,
        ),
        (
            vec![
                "CREATE RULE r AS ON UPDATE TO dbc_test_write.p
                 DO ALSO DELETE FROM dbc_test_write.big",
            ],
            update,
            1,
            100,
        ),
        // The server says that it deleted none.
        (
            vec![
                "CREATE RULE r AS ON DELETE TO dbc_test_write.p DO INSTEAD
                 UPDATE dbc_test_write.big SET a = 'x'",
            ],
            "DELETE FROM dbc_test_write.p",
            0,
            300,
        ),
    ] {
        let _turn = Turn::take();
        let mut other = tables(&more).await;
        let all = own + elsewhere;
        // A rule on `p` rewrites the hundred rows only once.
        let all = if own == 0 { all.min(100) } else { all };
        let affected = too_many(write(sql, Some(all - 1)).await);
        assert_eq!(affected, all, "{more:?}");
        assert_eq!(other.text(COUNT).await, "100", "{more:?}");
        assert_eq!(other.rows().await, "1x 2y 3z", "{more:?}");
        let report = write(sql, Some(all)).await.unwrap();
        assert_eq!(report.affected, [Some(all)], "{more:?}");
        assert_eq!(report.elsewhere, [all - own], "{more:?}");
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn the_cascade_can_be_made_in_the_same_change() {
    let _turn = Turn::take();
    let mut other = tables(&[]).await;
    let sql = "CREATE TABLE dbc_test_write.k (id int PRIMARY KEY);
        INSERT INTO dbc_test_write.k VALUES (1);
        ALTER TABLE dbc_test_write.big ADD FOREIGN KEY (p) REFERENCES dbc_test_write.k
            ON DELETE CASCADE;
        DELETE FROM dbc_test_write.k WHERE id = 1";
    assert_eq!(too_many(write(sql, Some(2)).await), 102);
    assert_eq!(other.text(COUNT).await, "100");
    let report = write(sql, Some(102)).await.unwrap();
    assert_eq!(report.affected, [None, Some(1), None, Some(101)]);
    assert_eq!(report.elsewhere, [0, 0, 0, 100]);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_write_inside_something_else_does_not_pass() {
    let _turn = Turn::take();
    let mut other = tables(&[]).await;
    let hidden = "WITH x AS (WITH y AS (SELECT 1) DELETE FROM dbc_test_write.big WHERE id > 0 \
                  RETURNING id) SELECT count(*) FROM x";
    for sql in [
        format!("CREATE TABLE dbc_test_write.z AS {hidden}"),
        format!("CREATE UNLOGGED TABLE dbc_test_write.z (n) AS {hidden} WITH NO DATA"),
        format!("CREATE MATERIALIZED VIEW dbc_test_write.z AS {hidden}"),
        format!("CREATE VIEW dbc_test_write.z AS {hidden}"),
        format!("EXPLAIN ANALYZE {hidden}"),
        format!("COPY ({hidden}) TO STDOUT"),
        format!("PREPARE a AS {hidden}"),
        format!("DECLARE a CURSOR FOR {hidden}"),
        "WITH x AS (SELECT 1) SELECT 1 INTO dbc_test_write.z".to_string(),
    ] {
        for max in [None, Some(1)] {
            let (at, error) = undone(write(&sql, max).await);
            assert!(matches!(error, DbError::Blocked(_)), "{sql}: {error:?}");
            assert_eq!(at, Some(0), "{sql}");
            assert_eq!(other.text(COUNT).await, "100", "{sql}");
        }
    }
    // What is a change from the outside is counted.
    let into = hidden.replace("SELECT count(*)", "SELECT id INTO dbc_test_write.z");
    assert_eq!(too_many(write(&into, Some(1)).await), 200);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn the_catalogue_is_not_written_through_anything() {
    let _turn = Turn::take();
    let mut other = tables(&[
        "CREATE VIEW dbc_test_write.v AS SELECT * FROM pg_catalog.pg_authid",
        "CREATE RULE r AS ON INSERT TO dbc_test_write.big
         DO ALSO UPDATE pg_catalog.pg_authid SET rolconnlimit = rolconnlimit",
    ])
    .await;
    // Nobody is what these look for, so not even by mistake would they change anything.
    let change = "SET rolconnlimit = rolconnlimit WHERE rolname = 'dbc_test_nobody'";
    for sql in [
        format!("UPDATE dbc_test_write.v {change}"),
        format!(
            "CREATE VIEW dbc_test_write.w AS SELECT * FROM dbc_test_write.v;
             UPDATE dbc_test_write.w {change}"
        ),
        format!(
            "WITH RECURSIVE b AS (DELETE FROM dbc_test_write.p WHERE false RETURNING 1), a(n) AS \
             (SELECT 1 UNION ALL SELECT n + 1 FROM a WHERE n < 1) SEARCH DEPTH FIRST BY n SET ord \
             UPDATE pg_authid {change}"
        ),
        "INSERT INTO dbc_test_write.big VALUES (1)".to_string(),
    ] {
        let (_, error) = undone(write(&sql, Some(100)).await);
        assert!(matches!(error, DbError::Blocked(_)), "{sql}: {error:?}");
        assert!(error.to_string().contains("tablas internas"), "{error}");
    }
    assert_eq!(other.text(COUNT).await, "100");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn what_cannot_be_counted_does_not_run() {
    let _turn = Turn::take();
    let mut other = tables(&[
        "CREATE EXTENSION postgres_fdw SCHEMA dbc_test_write",
        "DO $$BEGIN EXECUTE format('CREATE SERVER dbc_test_server FOREIGN DATA WRAPPER
             postgres_fdw OPTIONS (host ''127.0.0.1'', port ''5432'', dbname %L)',
             current_database()); END$$",
        "CREATE USER MAPPING FOR CURRENT_USER SERVER dbc_test_server
         OPTIONS (user 'dbcraft', password 'dbcraft_test')",
        "CREATE FOREIGN TABLE dbc_test_write.far (id int, a text) SERVER dbc_test_server
         OPTIONS (schema_name 'dbc_test_write', table_name 'big')",
        "CREATE FUNCTION dbc_test_write.f() RETURNS trigger LANGUAGE plpgsql AS
         $$BEGIN DELETE FROM dbc_test_write.far; RETURN NEW; END$$",
        "CREATE TRIGGER t BEFORE UPDATE ON dbc_test_write.p FOR EACH ROW
         EXECUTE FUNCTION dbc_test_write.f()",
        "CREATE FUNCTION dbc_test_write.g() RETURNS trigger LANGUAGE plpgsql AS
         $$BEGIN TRUNCATE dbc_test_write.big; RETURN NEW; END$$",
        "CREATE TRIGGER u BEFORE INSERT ON dbc_test_write.p FOR EACH ROW
         EXECUTE FUNCTION dbc_test_write.g()",
    ])
    .await;
    for (sql, reason) in [
        (
            "WITH x AS (DELETE FROM dbc_test_write.far RETURNING id) SELECT count(*) FROM x",
            "otro servidor",
        ),
        (
            "DELETE FROM dbc_test_write.far WHERE id = 1",
            "otro servidor",
        ),
        // Only when it runs is it known.
        (
            "UPDATE dbc_test_write.p SET a = 'w' WHERE id = 1",
            "otro servidor",
        ),
        (
            "UPDATE dbc_test_write.big SET a = 'w'; INSERT INTO dbc_test_write.p VALUES (4, 'w')",
            "pudo vaciar, quitar o cerrar",
        ),
    ] {
        let (_, error) = undone(write(sql, Some(1000)).await);
        assert!(matches!(error, DbError::Blocked(_)), "{sql}: {error:?}");
        assert!(error.to_string().contains(reason), "{sql}: {error}");
        assert_eq!(other.text(COUNT).await, "100", "{sql}");
    }
    // Reading from it is no problem.
    let sql = "INSERT INTO dbc_test_write.big SELECT id, a FROM dbc_test_write.far WHERE id < 3";
    assert_eq!(write(sql, Some(2)).await.unwrap().affected, [Some(2)]);
}

/// A trigger of `p` that does something with `big`.
fn trigger_that(does: &str, options: &str, when: &str) -> [String; 2] {
    [
        format!(
            "CREATE FUNCTION dbc_test_write.f() RETURNS trigger LANGUAGE plpgsql {options} AS
             $$BEGIN {does}; RETURN NULL; END$$"
        ),
        format!("CREATE {when} EXECUTE FUNCTION dbc_test_write.f()"),
    ]
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_table_that_a_trigger_empties_is_never_a_small_number() {
    const NOW: &str = "TRIGGER t AFTER UPDATE ON dbc_test_write.p FOR EACH STATEMENT";
    const LATER: &str = "CONSTRAINT TRIGGER t AFTER UPDATE ON dbc_test_write.p DEFERRABLE
                         INITIALLY DEFERRED FOR EACH ROW";
    const EMPTY: &str = "TRUNCATE dbc_test_write.big";
    let both = format!("DELETE FROM dbc_test_write.big; {EMPTY}");
    let update = "UPDATE dbc_test_write.p SET a = 'w' WHERE id = 1";
    let earlier = |sql: &str| format!("{sql}; {update}");
    for (does, options, when, sql) in [
        (EMPTY, "", NOW, update.to_string()),
        (EMPTY, "", LATER, update.to_string()),
        (&both, "", NOW, update.to_string()),
        ("DROP TABLE dbc_test_write.big", "", NOW, update.to_string()),
        (
            "DELETE FROM dbc_test_write.big",
            "SET track_counts = off",
            NOW,
            update.to_string(),
        ),
        (
            "DELETE FROM dbc_test_write.big",
            "SET track_counts = off",
            LATER,
            update.to_string(),
        ),
        // The change itself had already locked it.
        (
            EMPTY,
            "",
            NOW,
            earlier("ALTER TABLE dbc_test_write.big ADD COLUMN z int"),
        ),
        // Or even had written it again, so that it is emptied where it is.
        (
            EMPTY,
            "",
            NOW,
            earlier("ALTER TABLE dbc_test_write.big ALTER COLUMN id TYPE bigint"),
        ),
    ] {
        let _turn = Turn::take();
        let more = trigger_that(does, options, when);
        let mut other = tables(&[&more[0], &more[1]]).await;
        let (_, error) = undone(write(&sql, Some(1000)).await);
        assert!(
            matches!(error, DbError::Blocked(_)),
            "{does}, {sql}: {error:?}"
        );
        assert_eq!(other.text(COUNT).await, "100", "{does}, {sql}");
        assert_eq!(other.rows().await, "1x 2y 3z", "{does}, {sql}");
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_change_that_locks_tables_for_itself_is_still_counted() {
    let _turn = Turn::take();
    // Neither a temporary table nor a new one had anything to lose.
    let more = trigger_that(
        "CREATE TEMP TABLE IF NOT EXISTS x (a int) ON COMMIT DROP; TRUNCATE x;
         CREATE TABLE dbc_test_write.made AS SELECT 1 AS a",
        "",
        "TRIGGER t AFTER UPDATE ON dbc_test_write.p FOR EACH STATEMENT",
    );
    tables(&[&more[0], &more[1]]).await;
    let sql = "UPDATE dbc_test_write.big SET a = 'x';
        ALTER TABLE dbc_test_write.big ADD COLUMN z int;
        UPDATE dbc_test_write.big SET z = 1;
        TRUNCATE dbc_test_write.big;
        INSERT INTO dbc_test_write.big VALUES (1, 'n');
        COMMENT ON TABLE dbc_test_write.p IS 'uno';
        UPDATE dbc_test_write.p SET a = 'w' WHERE id = 1";
    let report = write(sql, Some(1000)).await.unwrap();
    let own = [Some(100), None, Some(100), None, Some(1), None];
    assert_eq!(report.affected[..6], own);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn the_catalogue_is_not_written_after_something_that_had_locked_it() {
    let _turn = Turn::take();
    let mut other = tables(&["CREATE SCHEMA dbc_test_uno"]).await;
    let owner = "SELECT string_agg(nspname, ' ') FROM pg_namespace WHERE nspname LIKE 'dbc_test_%o'
                 AND nspowner = current_user::regrole";
    let schemas = "CREATE VIEW dbc_test_write.v AS SELECT * FROM pg_namespace;
        ALTER SCHEMA dbc_test_uno RENAME TO dbc_test_dos_o;
        UPDATE dbc_test_write.v SET nspowner = (SELECT oid FROM pg_roles WHERE rolname =
            'pg_monitor') WHERE nspname = 'dbc_test_dos_o'";
    let comments = "CREATE VIEW dbc_test_write.v AS SELECT * FROM pg_description;
        COMMENT ON TABLE dbc_test_write.p IS 'dbc uno';
        UPDATE dbc_test_write.v SET description = 'dbc dos' WHERE description = 'dbc uno'";
    for sql in [schemas, comments] {
        let (at, error) = undone(write(sql, Some(100)).await);
        assert_eq!(at, Some(2), "{sql}");
        assert!(error.to_string().contains("tablas internas"), "{error}");
    }
    let left = other.text(owner).await;
    other.run("DROP SCHEMA dbc_test_uno").await;
    assert_eq!(left, "dbc_test_uno");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn the_tables_reached_by_a_key_are_named_before_asking() {
    let _turn = Turn::take();
    let mut other = tables(&[
        "CREATE TABLE dbc_test_write.pedido (id int PRIMARY KEY, otro int UNIQUE,
             p int REFERENCES dbc_test_write.p ON DELETE CASCADE ON UPDATE CASCADE)",
        "CREATE TABLE dbc_test_write.linea (pedido int REFERENCES dbc_test_write.pedido
             ON DELETE CASCADE)",
        "CREATE TABLE dbc_test_write.nota (p int REFERENCES dbc_test_write.p ON DELETE SET NULL)",
        "CREATE TABLE dbc_test_write.\"Libre\" (p int REFERENCES dbc_test_write.p)",
        "CREATE TABLE dbc_test_write.dia (id int, p int REFERENCES dbc_test_write.p
             ON DELETE CASCADE) PARTITION BY LIST (id)",
        "CREATE TABLE dbc_test_write.dia1 PARTITION OF dbc_test_write.dia FOR VALUES IN (1)",
        // In a circle, it has to end too.
        "ALTER TABLE dbc_test_write.p ADD COLUMN jefe int REFERENCES dbc_test_write.pedido
             ON DELETE CASCADE",
        "CREATE VIEW dbc_test_write.v AS SELECT * FROM dbc_test_write.p",
        "CREATE TABLE dbc_test_write.padre_de_regla (id int PRIMARY KEY)",
        "CREATE TABLE dbc_test_write.con_regla (p int REFERENCES dbc_test_write.padre_de_regla
             ON DELETE CASCADE)",
        "CREATE RULE r AS ON INSERT TO dbc_test_write.con_regla
             DO ALSO DELETE FROM dbc_test_write.p",
    ])
    .await;
    let foresee = |statements: Vec<&'static str>| async move {
        let found = PostgresDriver::new().foresee(&config(), &statements).await;
        found.unwrap()
    };
    let schema = |names: &[&str]| -> Vec<String> {
        let names = names.iter();
        names.map(|name| format!("dbc_test_write.{name}")).collect()
    };
    for sql in [
        "DELETE FROM dbc_test_write.p WHERE id = 1",
        "WITH d AS (DELETE FROM ONLY \"dbc_test_write\".P RETURNING id) SELECT * FROM d",
    ] {
        let found = foresee(vec!["INSERT INTO dbc_test_write.p VALUES (9)", sql]).await;
        assert!(!found.incomplete, "{sql}");
        let [effect] = &found.effects[..] else {
            panic!("{sql}: {found:?}");
        };
        assert_eq!(effect.statement, 1);
        assert_eq!(effect.deletes_in, schema(&["dia", "linea", "pedido"]));
        assert_eq!(effect.detaches_in, schema(&["nota"]));
        assert!(effect.changes_in.is_empty());
    }
    let found = foresee(vec!["UPDATE dbc_test_write.p SET id = 7 WHERE id = 1"]).await;
    assert_eq!(found.effects[0].changes_in, schema(&["pedido"]));
    assert!(found.effects[0].deletes_in.is_empty() && !found.incomplete);
    for sql in [
        // Not the key.
        "UPDATE dbc_test_write.p SET a = 'x' WHERE id = 1",
        "DELETE FROM dbc_test_write.linea",
    ] {
        assert_eq!(foresee(vec![sql]).await, Foresight::default(), "{sql}");
    }
    for statements in [
        vec!["DELETE FROM dbc_test_write.v WHERE id = 1"],
        vec!["DELETE FROM dbc_test_write.no_existe"],
        // A rule of a table that is reached, and of one that only gets rows.
        vec!["DELETE FROM dbc_test_write.con_regla"],
        vec!["DELETE FROM dbc_test_write.padre_de_regla"],
        vec!["INSERT INTO dbc_test_write.con_regla VALUES (1)"],
        // Names that the change itself makes, or gives another meaning.
        vec![
            "CREATE VIEW dbc_test_write.w AS SELECT * FROM dbc_test_write.p",
            "DELETE FROM dbc_test_write.w WHERE id = 1",
        ],
        vec![
            "CREATE OR REPLACE VIEW dbc_test_write.v AS SELECT * FROM dbc_test_write.pedido",
            "DELETE FROM dbc_test_write.v",
        ],
        vec![
            "ALTER TABLE dbc_test_write.p RENAME TO q",
            "DELETE FROM dbc_test_write.q",
        ],
        vec![
            "ALTER TABLE dbc_test_write.big ADD FOREIGN KEY (p) REFERENCES dbc_test_write.p
                 ON DELETE CASCADE",
            "DELETE FROM dbc_test_write.p",
        ],
    ] {
        let text = statements.join("; ");
        assert!(foresee(statements).await.incomplete, "{text}");
    }

    // Too many to read: some are named, and it is said that there are more. A busy server may not
    // even have the time to name them, and then that is said.
    other
        .run(
            "DO $$BEGIN FOR i IN 1..300 LOOP EXECUTE format('CREATE TABLE dbc_test_write.hija%s
             (p int REFERENCES dbc_test_write.p ON DELETE CASCADE)', i); END LOOP; END$$",
        )
        .await;
    let since = std::time::Instant::now();
    let found = foresee(vec!["DELETE FROM dbc_test_write.p"]).await;
    let elapsed = since.elapsed();
    println!("300 tables: {elapsed:?}");
    let named = found.effects.first().map_or(0, |e| e.deletes_in.len());
    let ran_out = named == 0 && elapsed >= std::time::Duration::from_secs(2);
    assert!(found.incomplete && (named >= 199 || ran_out), "{named}");

    // Nobody answers.
    let mut far = config();
    far.url = None;
    far.host = Some("127.0.0.1".to_string());
    far.port = Some(1);
    let found = PostgresDriver::new();
    let found = found.foresee(&far, &["DELETE FROM a"]).await.unwrap();
    assert!(found.incomplete);
}
