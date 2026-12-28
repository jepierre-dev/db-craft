//! What a change really does in a file of SQLite, however it is written, against what is approved,
//! told and foreseen.
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{
    split_statements, ApprovedWrite, CommitPermit, ConnectionConfig, DatabaseDriver, DbError,
    EngineKind, Foresight, SideEffect, WriteError, WriteLimits, WriteReport,
};
use dbcraft_sqlite::SqliteDriver;
use rusqlite::Connection;

/// Two clients, a hundred orders of the first one, a line of each order and a loose note.
const START: &str = "
    CREATE TABLE cliente (id INTEGER PRIMARY KEY, correo TEXT UNIQUE, nombre TEXT);
    CREATE TABLE pedido (id INTEGER PRIMARY KEY,
        cliente INTEGER REFERENCES cliente (id) ON DELETE CASCADE);
    CREATE TABLE linea (pedido INTEGER REFERENCES pedido ON DELETE CASCADE, n INTEGER,
        PRIMARY KEY (pedido, n)) WITHOUT ROWID;
    CREATE TABLE nota (cliente INTEGER REFERENCES cliente (id) ON DELETE SET NULL);
    CREATE TABLE suelta (id INTEGER PRIMARY KEY, a TEXT);
    INSERT INTO cliente VALUES (1, 'a', 'Ana'), (2, 'b', 'Bea');
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100)
        INSERT INTO pedido SELECT i, 1 FROM n;
    INSERT INTO linea SELECT id, 1 FROM pedido;
    INSERT INTO nota VALUES (1);
    INSERT INTO suelta VALUES (1, 'x'), (2, 'y');";
const REBUILD: &str = "
    CREATE TABLE cliente_nuevo (id INTEGER PRIMARY KEY, correo TEXT, nombre TEXT NOT NULL);
    INSERT INTO cliente_nuevo SELECT id, correo, nombre FROM cliente;
    DROP TABLE cliente;
    ALTER TABLE cliente_nuevo RENAME TO cliente";

struct Shop(PathBuf);

impl Shop {
    fn new(more: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-count-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let shop = Self(dir);
        shop.other().execute_batch(START).unwrap();
        shop.other().execute_batch(more).unwrap();
        shop
    }

    fn other(&self) -> Connection {
        Connection::open(self.0.join("data.db")).unwrap()
    }

    fn config(&self) -> ConnectionConfig {
        let file = self.0.join("data.db");
        let mut config = ConnectionConfig::sqlite_file("shop", file.to_str().unwrap());
        config.color_tag = Some("dev".to_string());
        config
    }

    async fn write(&self, sql: &str, max: u64) -> Result<WriteReport, WriteError> {
        let limits = WriteLimits {
            max_rows: Some(max),
            lock_timeout: Duration::from_millis(400),
            statement_timeout: Duration::from_secs(30),
            total_timeout: Duration::from_secs(60),
        };
        let found = split_statements(sql, EngineKind::Sqlite);
        let ranges: Vec<Range<usize>> = found.iter().map(|s| s.start..s.end).collect();
        let change = ApprovedWrite::new(sql.into(), EngineKind::Sqlite, ranges, limits).unwrap();
        let writer = SqliteDriver::new().open_writer(&self.config()).await;
        writer.unwrap().write(change, Arc::new(Yes)).await
    }

    async fn foresee(&self, sql: &str) -> Foresight {
        let found = split_statements(sql, EngineKind::Sqlite);
        let statements: Vec<_> = found.iter().map(|s| s.sql).collect();
        let driver = SqliteDriver::new();
        driver.foresee(&self.config(), &statements).await.unwrap()
    }

    fn rows(&self) -> [i64; 5] {
        let count = |sql: &str| self.other().query_row(sql, [], |r| r.get(0)).unwrap();
        [
            count("SELECT count(*) FROM cliente"),
            count("SELECT count(*) FROM pedido"),
            count("SELECT count(*) FROM linea"),
            count("SELECT count(cliente) FROM nota"),
            count("SELECT count(*) FROM suelta"),
        ]
    }
}

impl Drop for Shop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Yes;

impl CommitPermit for Yes {
    fn authorize_commit(&self) -> Result<(), String> {
        Ok(())
    }
}

const ALL: [i64; 5] = [2, 100, 100, 1, 2];

#[tokio::test]
async fn every_row_counts_whoever_changes_it() {
    let trigger = "CREATE TRIGGER g AFTER UPDATE ON suelta BEGIN DELETE FROM linea; END";
    let view = "CREATE VIEW v AS SELECT id FROM pedido;
        CREATE TRIGGER g INSTEAD OF DELETE ON v BEGIN DELETE FROM pedido WHERE id = old.id; END";
    let by_itself = "CREATE TABLE u (a UNIQUE ON CONFLICT REPLACE, b UNIQUE ON CONFLICT REPLACE);
        INSERT INTO u VALUES (1, 1), (2, 2)";
    let no_rowid = "CREATE TABLE u (a PRIMARY KEY, b UNIQUE) WITHOUT ROWID;
        INSERT INTO u VALUES (1, 1), (2, 2)";
    // A query in a `WITH` named like the verb must not hide the rows the real `REPLACE` takes out.
    let named_replace = "CREATE TABLE au (k INTEGER UNIQUE, v TEXT);
        INSERT INTO au VALUES (1, 'a'), (2, 'b'), (3, 'c'), (4, 'd'), (5, 'e')";
    // Three rows are replaced by one that has a value of each.
    let au = "CREATE TABLE au (id INTEGER PRIMARY KEY, a UNIQUE, b UNIQUE);
        INSERT INTO au VALUES (1, 1, 1), (2, 2, 2), (3, 3, 3);";
    let on = "CREATE TRIGGER g AFTER INSERT ON suelta BEGIN";
    let inherits = format!("{au} {on} INSERT INTO au VALUES (1, 2, 3); END");
    let trigger_replaces = format!("{au} {on} INSERT OR REPLACE INTO au VALUES (1, 2, 3); END");
    let updates = format!("{au} {on} UPDATE OR REPLACE au SET a = 2, b = 3 WHERE id = 1; END");
    let chained = format!(
        "{au} CREATE TABLE medio (a); {on} INSERT INTO medio VALUES (1); END;
         CREATE TRIGGER h AFTER INSERT ON medio BEGIN REPLACE INTO au VALUES (1, 2, 3); END"
    );
    let without_rowid = format!(
        "CREATE TABLE au (id PRIMARY KEY, a UNIQUE) WITHOUT ROWID;
         INSERT INTO au VALUES (1, 1), (2, 2);
         {on} INSERT OR REPLACE INTO au VALUES (1, 2); END"
    );
    let by_itself_later = format!("{by_itself}; {on} INSERT INTO u VALUES (1, 2); END");
    let parent = format!("{on} REPLACE INTO cliente VALUES (1, 'a', 'Eva'); END");
    let through_view = "CREATE VIEW v AS SELECT * FROM suelta;
        CREATE TRIGGER g INSTEAD OF INSERT ON v
        BEGIN INSERT INTO suelta VALUES (new.id, new.a); END";
    let (add, add_or_replace) = (
        "INSERT INTO suelta VALUES (3, 'z')",
        "INSERT OR REPLACE INTO suelta VALUES (3, 'z')",
    );
    for (more, sql, own, elsewhere) in [
        (inherits.as_str(), add_or_replace, 1, 4),
        (&trigger_replaces, add, 1, 4),
        // The row that changes, and the two in its way.
        (&updates, add, 1, 3),
        (&chained, add, 1, 5),
        (&by_itself_later, add, 1, 3),
        // The client, the new one, the orders, their lines and the note.
        (&parent, add, 1, 203),
        (through_view, "REPLACE INTO v VALUES (1, 'z')", 0, 2),
        // Nobody says in which table each row was: the one of the statement is not mixed up.
        (&without_rowid, add, 1, 3),
        // An order and its line for each of the hundred, and the note.
        ("", "DELETE FROM cliente WHERE id = 1", 1, 201),
        // The same and the client that was there.
        (
            "",
            "INSERT OR REPLACE INTO cliente VALUES (1, 'a', 'Eva')",
            1,
            202,
        ),
        ("", "REPLACE INTO cliente VALUES (2, 'a', 'Eva')", 1, 203),
        (
            "",
            "UPDATE OR REPLACE cliente SET correo = 'a' WHERE id = 2",
            1,
            202,
        ),
        ("", "INSERT OR REPLACE INTO suelta VALUES (3, 'z')", 1, 0),
        (
            "",
            "INSERT INTO suelta VALUES (1, 'z') ON CONFLICT DO UPDATE SET a = 'z'",
            1,
            0,
        ),
        ("", "UPDATE suelta SET a = replace(a, 'x', 'z')", 2, 0),
        (trigger, "UPDATE suelta SET a = 'z' WHERE id = 1", 1, 100),
        // SQLite says that it changed none.
        (view, "DELETE FROM v", 0, 200),
        (by_itself, "INSERT INTO u VALUES (1, 2)", 1, 2),
        (no_rowid, "INSERT OR REPLACE INTO u VALUES (1, 2)", 1, 2),
        (no_rowid, "UPDATE OR REPLACE u SET b = 1 WHERE a = 2", 1, 1),
        (
            named_replace,
            "WITH replace(k) AS (VALUES (1), (2), (3), (4), (5)) \
             INSERT OR REPLACE INTO au(k, v) SELECT k, 'z' FROM replace",
            5,
            5,
        ),
    ] {
        let shop = Shop::new(more);
        let all = own + elsewhere;
        match shop.write(sql, all - 1).await {
            Err(WriteError::TooManyRows { affected, .. }) => assert_eq!(affected, all, "{sql}"),
            other => panic!("{sql}: {other:?}"),
        }
        assert_eq!(shop.rows(), ALL, "{sql}");
        let report = shop.write(sql, all).await.unwrap();
        assert_eq!(report.affected, [Some(all)], "{sql}");
        assert_eq!(report.elsewhere, [elsewhere], "{sql}");
    }
}

#[tokio::test]
async fn dropping_a_table_never_takes_rows_of_others_with_it() {
    let renamed = "ALTER TABLE cliente RENAME TO viejo; DROP TABLE viejo";
    for sql in [REBUILD, "DROP TABLE cliente", "DROP TABLE pedido", renamed] {
        let shop = Shop::new("");
        match shop.write(sql, 1000).await {
            Err(WriteError::Undone {
                error: DbError::Blocked(why),
                ..
            }) => assert!(
                why.contains("«linea»") && why.contains("ALTER TABLE"),
                "{why}"
            ),
            other => panic!("{sql}: {other:?}"),
        }
        assert_eq!(shop.rows(), ALL, "{sql}");
    }
    // Nobody depends on these.
    let itself = "CREATE TABLE jefe (id INTEGER PRIMARY KEY, de REFERENCES jefe ON DELETE CASCADE);
        INSERT INTO jefe VALUES (1, NULL), (2, 1), (3, 2);
        CREATE VIRTUAL TABLE texto USING fts5(a); INSERT INTO texto VALUES ('uno')";
    for sql in [
        "DROP TABLE suelta",
        "DROP TABLE linea",
        "DROP TABLE jefe",
        "DROP TABLE texto",
        // First what depends on it, in plain sight.
        "DELETE FROM pedido; UPDATE nota SET cliente = NULL; DROP TABLE cliente",
        "DELETE FROM cliente; DROP TABLE cliente",
    ] {
        let shop = Shop::new(itself);
        let foreseen = shop.foresee(sql).await;
        assert_eq!(foreseen.refusal, None, "{sql}");
        shop.write(sql, 1000)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
}

#[tokio::test]
async fn what_depends_on_it_is_known_before_asking() {
    let shop = Shop::new("CREATE TABLE vacia (c REFERENCES cliente ON DELETE CASCADE)");
    let foreseen = shop.foresee(REBUILD).await;
    let why = foreseen.refusal.unwrap();
    assert!(
        why.starts_with("sentencia 3: al quitar filas de «cliente»"),
        "{why}"
    );
    assert!(why.contains("editor de tablas"), "{why}");
    assert_eq!(foreseen.effects.len(), 1);
    let effect = &foreseen.effects[0];
    assert_eq!((effect.statement, effect.table.as_str()), (2, "cliente"));
    assert_eq!(effect.deletes_in, ["pedido", "linea"]);
    assert_eq!(effect.detaches_in, ["nota"]);

    for (sql, statement) in [
        ("DELETE FROM CLIENTE WHERE id = 1", 0),
        ("INSERT OR REPLACE INTO cliente VALUES (1, 'a', 'Eva')", 0),
        // Known only by following the change.
        ("ALTER TABLE cliente RENAME TO viejo; DROP TABLE viejo", 1),
        ("ALTER TABLE cliente RENAME TO viejo; DELETE FROM viejo", 1),
    ] {
        let foreseen = shop.foresee(sql).await;
        assert_eq!(foreseen.effects.len(), 1, "{sql}");
        assert_eq!(foreseen.effects[0].statement, statement, "{sql}");
        assert_eq!(foreseen.effects[0].deletes_in, ["pedido", "linea"], "{sql}");
    }
    for sql in [
        "UPDATE cliente SET nombre = 'x'",
        "DELETE FROM suelta",
        "DELETE FROM vacia",
        "CREATE TABLE z (a); DROP TABLE z",
        // It stops looking, but not for long.
        "INSERT INTO suelta WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
         SELECT count(*), 1 FROM n",
    ] {
        assert_eq!(shop.foresee(sql).await, Foresight::default(), "{sql}");
    }
    assert_eq!(shop.rows(), ALL);
}

/// Tables as they are left by a program that registers its own functions and collations.
const ODD: &str = "
    CREATE TABLE rara (id INTEGER PRIMARY KEY, a TEXT CHECK (length(a) > 0));
    CREATE TABLE otra (id INTEGER PRIMARY KEY, a TEXT COLLATE NOCASE UNIQUE);
    PRAGMA writable_schema = ON;
    UPDATE sqlite_master SET sql = replace(sql, 'length', 'mi_funcion') WHERE name = 'rara';
    UPDATE sqlite_master SET sql = replace(sql, 'NOCASE', 'MIORDEN') WHERE name = 'otra';
    PRAGMA writable_schema = RESET";

#[tokio::test]
async fn an_odd_table_does_not_hide_what_the_others_lose() {
    let shop = Shop::new(ODD);
    let foreseen = shop.foresee("DELETE FROM cliente WHERE id = 1").await;
    assert_eq!(foreseen.effects.len(), 1);
    assert_eq!(foreseen.effects[0].deletes_in, ["pedido", "linea"]);
    assert!(foreseen.incomplete);
    let foreseen = shop.foresee("DROP TABLE cliente").await;
    assert!(foreseen.refusal.is_some() && foreseen.incomplete);
}

#[tokio::test]
async fn a_rehearsal_that_ends_halfway_says_so() {
    let slow = "CREATE TABLE lento AS WITH RECURSIVE n(i) AS \
                (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT max(i) AS m FROM n";
    let endless = "INSERT INTO nota WITH RECURSIVE n(i) AS \
                   (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT max(i) FROM n";
    // Enough for the clock to be looked at while reading the keys.
    let many = (0..400)
        .map(|i| format!("CREATE TABLE z{i} (a REFERENCES suelta (id) ON UPDATE CASCADE);"));
    let many: String = many.collect();
    let shop = Shop::new(&format!("CREATE VIRTUAL TABLE texto USING fts5(a); {many}"));
    for (sql, is_incomplete) in [
        (
            format!("{slow}; ALTER TABLE cliente RENAME TO viejo; DELETE FROM viejo"),
            true,
        ),
        // What is cut only adds rows, and nobody looks at what comes next.
        (format!("{endless}; DELETE FROM cliente"), true),
        // Full-text tables are not copied.
        (
            "ALTER TABLE texto RENAME TO t; DELETE FROM suelta".to_string(),
            true,
        ),
        // A row that does not fit changes nothing of what comes next.
        (
            "INSERT INTO nota VALUES (9); DELETE FROM suelta".to_string(),
            false,
        ),
        ("INSERT INTO texto VALUES ('uno')".to_string(), false),
        ("UPDATE texto SET a = 'uno'".to_string(), false),
    ] {
        assert_eq!(shop.foresee(&sql).await.incomplete, is_incomplete, "{sql}");
    }
}

/// The key of a country is in its cities, and the one of a city in its streets.
const PLACES: &str = "
    CREATE TABLE pais (id INTEGER PRIMARY KEY, codigo TEXT UNIQUE, nombre TEXT);
    CREATE TABLE ciudad (pais TEXT UNIQUE REFERENCES pais (codigo)
        ON UPDATE CASCADE ON DELETE SET NULL);
    CREATE TABLE calle (ciudad TEXT REFERENCES ciudad (pais) ON UPDATE CASCADE);
    CREATE TABLE sello (pais INTEGER REFERENCES pais ON UPDATE SET NULL);
    CREATE TABLE vacio (pais TEXT REFERENCES pais (codigo) ON UPDATE CASCADE);
    CREATE TABLE fijo (pais TEXT REFERENCES pais (codigo));
    INSERT INTO pais VALUES (1, 'co', 'Colombia'), (2, 'pe', 'Perú');
    INSERT INTO ciudad VALUES ('co');
    INSERT INTO calle VALUES ('co');
    INSERT INTO sello VALUES (1);";

#[tokio::test]
async fn changing_a_key_names_the_tables_that_change_with_it() {
    let shop = Shop::new(PLACES);
    let by_code = &["calle", "ciudad"][..];
    for (sql, changes) in [
        ("UPDATE pais SET codigo = 'x' WHERE id = 1", by_code),
        (
            "UPDATE main.PAIS SET (nombre, \"Codigo\") = ('a', 'x')",
            by_code,
        ),
        (
            "INSERT INTO pais VALUES (1, 'x', '') ON CONFLICT (id) DO UPDATE SET codigo = 'x'",
            by_code,
        ),
        (
            "ALTER TABLE pais RENAME TO p; UPDATE p SET codigo = 'x'",
            by_code,
        ),
        // The key that is the `rowid`, however it is called.
        ("UPDATE pais SET id = 9 WHERE id = 1", &["sello"]),
        ("UPDATE pais SET rowid = 9 WHERE id = 1", &["sello"]),
        ("UPDATE pais SET nombre = 'x'", &[]),
        ("UPDATE calle SET ciudad = NULL", &[]),
    ] {
        let foreseen = shop.foresee(sql).await;
        assert!(!foreseen.incomplete, "{sql}");
        let mut found: Vec<_> = foreseen
            .effects
            .iter()
            .flat_map(|e| &e.changes_in)
            .collect();
        found.sort();
        assert_eq!(found, changes, "{sql}");
        let others = |e: &SideEffect| e.deletes_in.is_empty() && e.detaches_in.is_empty();
        assert!(foreseen.effects.iter().all(others), "{sql}");
    }
    // The city loses its country, and its streets go after it.
    let foreseen = shop.foresee("DELETE FROM pais WHERE id = 1").await;
    assert_eq!(foreseen.effects[0].detaches_in, ["ciudad"]);
    assert_eq!(foreseen.effects[0].changes_in, ["calle"]);

    // A view is not in the copy, so this one cannot be read there.
    let view = "CREATE VIEW v AS SELECT 'x' AS a; UPDATE pais SET codigo = (SELECT a FROM v)";
    assert!(!shop.foresee(view).await.incomplete);
    shop.other()
        .execute_batch("CREATE VIEW w AS SELECT 'x' AS a")
        .unwrap();
    let sql = "UPDATE pais SET codigo = (SELECT a FROM w)";
    assert!(shop.foresee(sql).await.incomplete);

    // What was foreseen is what happens.
    let report = shop
        .write("UPDATE pais SET codigo = 'x' WHERE id = 1", 9)
        .await;
    let report = report.unwrap();
    assert_eq!(
        (report.affected, report.elsewhere),
        (vec![Some(3)], vec![2])
    );
}

/// Its triggers say what it does.
#[tokio::test]
async fn writing_through_a_view_says_that_it_could_not_be_checked() {
    let view = "CREATE VIEW v AS SELECT * FROM cliente;
        CREATE TRIGGER quita INSTEAD OF DELETE ON v
            BEGIN DELETE FROM cliente WHERE id = old.id; END";
    let shop = Shop::new(view);
    for (sql, is_incomplete) in [
        ("DELETE FROM v WHERE id = 1", true),
        ("UPDATE v SET nombre = 'x'", true),
        (
            "CREATE VIEW w AS SELECT * FROM cliente; DELETE FROM w",
            true,
        ),
        (
            "CREATE TABLE w (a); INSERT INTO w VALUES (1); DELETE FROM w",
            false,
        ),
        ("CREATE TEMP TABLE w (a); DELETE FROM w", true),
        ("DELETE FROM cliente WHERE id = 1", false),
    ] {
        assert_eq!(shop.foresee(sql).await.incomplete, is_incomplete, "{sql}");
    }
}
