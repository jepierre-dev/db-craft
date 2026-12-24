use super::*;
use EngineKind::{Postgres, Sqlite};
use RefusalReason::*;

fn refused(sql: &str, engine: EngineKind) -> RefusalReason {
    match review_write(sql, engine) {
        Err(refusal) => refusal.reason,
        Ok(review) => panic!("{engine}: {sql:?} -> {review:?}"),
    }
}

#[test]
fn rows_and_structure_are_admitted() {
    for (sql, kind) in [
        (
            "INSERT INTO t VALUES (1) ON CONFLICT DO NOTHING",
            WriteKind::Rows,
        ),
        ("update t set owner = 1 where id = 2", WriteKind::Rows),
        ("/* x */ DELETE FROM app.pg_t WHERE a = 1", WriteKind::Rows),
        (
            "MERGE INTO t USING u ON t.a = u.a WHEN MATCHED THEN DELETE",
            WriteKind::Rows,
        ),
        (
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            WriteKind::Rows,
        ),
        ("WITH a AS (SELECT 1) UPDATE t SET a = 1", WriteKind::Rows),
        ("TRUNCATE t", WriteKind::Truncate),
        (
            "CREATE UNLOGGED TABLE t (a int REFERENCES b ON DELETE CASCADE)",
            WriteKind::Structure,
        ),
        (
            "CREATE TABLE t (delete bool, role text, \"grant\" text)",
            WriteKind::Structure,
        ),
        (
            "CREATE UNIQUE INDEX i ON t (lower(a))",
            WriteKind::Structure,
        ),
        (
            "CREATE TABLE u AS WITH a AS (SELECT * FROM t FOR NO KEY UPDATE) TABLE a",
            WriteKind::Structure,
        ),
        (
            "CREATE MATERIALIZED VIEW v AS SELECT 1",
            WriteKind::Structure,
        ),
        ("CREATE SEQUENCE s", WriteKind::Structure),
        ("ALTER TYPE t ADD VALUE 'x'", WriteKind::Structure),
        ("CREATE SCHEMA IF NOT EXISTS app", WriteKind::Structure),
        (
            "ALTER TABLE t ADD COLUMN owner text, DROP COLUMN trigger",
            WriteKind::Structure,
        ),
        ("DROP VIEW v", WriteKind::Structure),
        ("COMMENT ON COLUMN t.a IS 'x'", WriteKind::Structure),
    ] {
        let review = review_write(sql, Postgres).unwrap_or_else(|e| panic!("{sql}: {e}"));
        assert_eq!(review.statements[0].kind, kind, "{sql}");
        assert_eq!(review.changes_rows(), kind == WriteKind::Rows);
    }
    for sql in [
        "INSERT OR REPLACE INTO t VALUES (1)",
        "REPLACE INTO t VALUES (1)",
        "ALTER TABLE [t] RENAME TO `u`",
    ] {
        assert!(review_write(sql, Sqlite).is_ok(), "{sql}");
    }
}

#[test]
fn the_rest_is_refused_for_what_it_is() {
    for (sql, reason) in [
        ("", Empty),
        (" ; -- nada\n;", Empty),
        ("SELECT 1", OnlyReads),
        ("WITH a AS (SELECT 1) SELECT * FROM a", OnlyReads),
        ("EXPLAIN ANALYZE DELETE FROM t", OnlyReads),
        ("SELECT * INTO u FROM t", NotAdmitted),
        ("BEGIN", Transaction),
        ("/**/ commit", Transaction),
        ("PREPARE TRANSACTION 'x'", Transaction),
        ("SAVEPOINT a", Transaction),
        ("VACUUM t", OutsideTransaction),
        (
            "CREATE UNIQUE INDEX CONCURRENTLY i ON t (a)",
            OutsideTransaction,
        ),
        (
            "ALTER TABLE t DETACH PARTITION p CONCURRENTLY",
            OutsideTransaction,
        ),
        ("CREATE DATABASE x", OutsideTransaction),
        ("ALTER SYSTEM SET a = 1", OutsideTransaction),
        ("SET search_path = x", Settings),
        ("COPY t FROM PROGRAM 'x'", Files),
        ("DO $$ BEGIN END $$", RunsCode),
        ("CALL p()", RunsCode),
        (
            "CREATE OR REPLACE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
            RunsCode,
        ),
        (
            "CREATE CONSTRAINT TRIGGER t AFTER INSERT ON u EXECUTE FUNCTION f()",
            RunsCode,
        ),
        ("ALTER TABLE t DISABLE TRIGGER ALL", RunsCode),
        ("ALTER TABLE t ENABLE ALWAYS RULE r", RunsCode),
        ("CREATE EXTENSION x", RunsCode),
        (
            "DELETE FROM t WHERE pg_terminate_backend(a)",
            ForbiddenFunction,
        ),
        (
            "CREATE TABLE t (a text DEFAULT pg_read_file('x'))",
            ForbiddenFunction,
        ),
        ("GRANT ALL ON t TO u", Permissions),
        ("ALTER ROLE r SUPERUSER", Permissions),
        (
            "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO r",
            Permissions,
        ),
        ("ALTER TABLE t OWNER TO r", Permissions),
        ("ALTER TABLE t DISABLE ROW LEVEL SECURITY", Permissions),
        ("DROP OWNED BY r", Permissions),
        ("CREATE SCHEMA s GRANT ALL ON t TO r", Permissions),
        ("CREATE SCHEMA s CREATE TABLE t (a int)", NotAdmitted),
        (
            "CREATE TABLE u AS WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            HiddenWrite,
        ),
        (
            "CREATE TABLE u AS WITH d AS NOT MATERIALIZED (UPDATE t SET a = 1 RETURNING a) TABLE d",
            HiddenWrite,
        ),
        (
            "CREATE TABLE u AS WITH x AS (WITH y AS (SELECT 1) DELETE FROM t RETURNING a) TABLE x",
            HiddenWrite,
        ),
        (
            "CREATE MATERIALIZED VIEW u AS WITH RECURSIVE a(n) AS (SELECT 1 UNION ALL SELECT 1 \
             FROM a) SEARCH DEPTH FIRST BY n SET key UPDATE t SET a = 1",
            HiddenWrite,
        ),
        (
            "WITH x AS (DELETE FROM t RETURNING 1), a(n) AS (SELECT 1) SEARCH BREADTH FIRST BY n \
             SET o UPDATE pg_authid SET rolsuper = true WHERE true",
            SystemTable,
        ),
        ("CREATE TEMP TABLE t (a int)", Temporary),
        ("CREATE OR REPLACE TEMPORARY VIEW v AS SELECT 1", Temporary),
        ("CREATE TABLE IF NOT EXISTS pg_temp.t (a int)", Temporary),
        ("UPDATE t SET a = setval('s', 1)", ForbiddenFunction),
        (
            "UPDATE pg_authid SET rolsuper = true WHERE true",
            SystemTable,
        ),
        (
            "DELETE FROM ONLY (pg_catalog.pg_proc) WHERE true",
            SystemTable,
        ),
        (
            "WITH a AS (UPDATE \"pg_class\" SET relacl = NULL RETURNING 1) SELECT 1",
            SystemTable,
        ),
        ("DROP TABLE U&\"\\0074\"", EscapedName),
        ("DELETE FROM t WHERE a = :id", Parameter),
        ("DELETE FROM t WHERE a = $1", Parameter),
        ("LOCK TABLE t", NotAdmitted),
        ("REPLACE INTO t VALUES (1)", NotInThisEngine),
        ("(DELETE FROM t)", NotAdmitted),
    ] {
        assert_eq!(refused(sql, Postgres), reason, "{sql}");
    }
    for (sql, reason) in [
        ("PRAGMA writable_schema = 1", Settings),
        ("ATTACH 'x' AS y", Files),
        ("CREATE VIRTUAL TABLE t USING fts5(a)", RunsCode),
        (
            "CREATE TEMP TRIGGER t AFTER INSERT ON u BEGIN SELECT 1; END",
            RunsCode,
        ),
        ("INSERT OR ROLLBACK INTO t VALUES (1)", Transaction),
        (
            "CREATE TABLE t (a UNIQUE ON CONFLICT ROLLBACK)",
            Transaction,
        ),
        ("TRUNCATE t", NotInThisEngine),
        ("CREATE SCHEMA s", NotInThisEngine),
        (
            "MERGE INTO t USING u ON true WHEN MATCHED THEN DELETE",
            NotInThisEngine,
        ),
        ("CREATE TEMP TABLE t (a)", Temporary),
        ("CREATE TABLE \"temp\".t AS SELECT 1", Temporary),
        ("DELETE FROM t WHERE a = ?1", Parameter),
        ("DELETE FROM t WHERE a = @id", Parameter),
    ] {
        assert_eq!(refused(sql, Sqlite), reason, "{sql}");
    }
}

#[test]
fn the_message_says_which_statement_and_never_the_sql() {
    let refusal = review_write("DELETE FROM t WHERE a = 'clave'; GRANT x TO y", Postgres);
    let refusal = refusal.unwrap_err();
    assert_eq!(refusal.statement, Some(2));
    assert_eq!(
        refusal.to_string(),
        "Sentencia 2: los roles, los permisos y los dueños no se cambian desde aquí."
    );
    let review = review_write("DELETE FROM t WHERE a = 'clave'", Postgres).unwrap();
    assert!(!format!("{review:?}").contains("clave"));
}

#[test]
fn text_that_can_be_read_in_two_ways_is_refused() {
    let hidden = "DELETE FROM t WHERE a = 1 -- x\r OR true";
    assert_eq!(refused(hidden, Postgres), LoneCarriageReturn);
    assert_eq!(refused(hidden, Sqlite), LoneCarriageReturn);
    assert_eq!(refused("DELETE FROM t \0", Sqlite), ControlCharacter);
    assert_eq!(refused("DELETE\u{b}FROM t", Postgres), ControlCharacter);
    assert_eq!(refused("DELETE FROM t \u{9b}", Postgres), ControlCharacter);
    for sql in [
        "DELETE FROM t /* /* */ WHERE a = 1 -- */",
        "/* a\n /* b */ DELETE FROM t",
        "DELETE FROM t; -- x\n /*/* */",
    ] {
        assert_eq!(refused(sql, Sqlite), NestedComment, "{sql}");
    }
    for sql in [
        "DELETE FROM t -- /* /*\r\n WHERE a = '/* /* */'",
        "DELETE FROM t /* a */ /* b */ WHERE a = 4 / 2 - 1",
    ] {
        assert!(review_write(sql, Sqlite).is_ok(), "{sql}");
    }
    assert!(review_write("DELETE FROM t /* /* */ */", Postgres).is_ok());
}

#[test]
fn what_a_person_cannot_read_whole_is_refused() {
    let long = format!("DELETE FROM t WHERE a = '{}'", "x".repeat(MAX_WRITE_BYTES));
    assert_eq!(refused(&long, Postgres), TooLong);
    let fits = "DELETE FROM t;".repeat(MAX_WRITE_STATEMENTS);
    assert_eq!(review_write(&fits, Postgres).unwrap().statements.len(), 50);
    assert_eq!(
        refused(&(fits + "DELETE FROM t"), Postgres),
        TooManyStatements
    );
}

#[test]
fn each_statement_is_a_slice_of_the_text_with_its_risks() {
    let sql = "-- año\r\nUPDATE t SET a = ';' ;\r\n\tDROP TABLE \"ñ;\" CASCADE; ";
    let review = review_write(sql, Postgres).unwrap();
    let slices: Vec<_> = review
        .statements
        .iter()
        .map(|s| &sql[s.range.clone()])
        .collect();
    assert_eq!(
        slices,
        [
            "-- año\r\nUPDATE t SET a = ';'",
            "DROP TABLE \"ñ;\" CASCADE"
        ]
    );
    assert_eq!(
        review.statements[0].risks,
        [StatementRisk::UpdateWithoutWhere]
    );
    assert_eq!(
        review.statements[1].risks,
        [StatementRisk::Drop, StatementRisk::DropCascade]
    );
}

#[test]
fn a_repeated_proposal_is_recognised_however_it_is_laid_out() {
    let print = |sql: &str| review_write(sql, Postgres).unwrap().fingerprint;
    let first = print("DELETE FROM t WHERE a = 'X'");
    for same in [
        "delete\n from t -- otra vez\n where a='X';",
        ";; DELETE /* x */ FROM T WHERE a = 'X' ;",
    ] {
        assert_eq!(print(same), first, "{same}");
    }
    for other in [
        "DELETE FROM t WHERE a = 'x'",
        "DELETE FROM \"T\" WHERE a = 'X'",
        "DELETE FROM t WHERE a = 'X' OR true",
        "DELETE FROM t; DELETE FROM t WHERE a = 'X'",
    ] {
        assert_ne!(print(other), first, "{other}");
    }
}
