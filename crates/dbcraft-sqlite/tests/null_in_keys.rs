//! What the model says about NULL in a primary key, against what SQLite does.
use dbcraft_core::domain::schema::QualifiedName;
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DbValue, EngineKind, ExecutionOutcome, QueryOptions,
};
use dbcraft_sqlite::SqliteDriver;

/// The key is always `k`. The second value is whether a row can end up with NULL in it.
const TABLES: [(&str, bool); 15] = [
    ("k integer primary key, v", false),
    ("k INTEGER PRIMARY KEY AUTOINCREMENT, v", false),
    ("k INTEGER, v, PRIMARY KEY (k)", false),
    ("k INTEGER, v, PRIMARY KEY (k DESC)", false),
    // Only the exact type is another name for the row number.
    ("k INT PRIMARY KEY, v", true),
    ("k BIGINT PRIMARY KEY, v", true),
    ("k INTEGER(8) PRIMARY KEY, v", true),
    ("k TEXT PRIMARY KEY, v", true),
    ("k PRIMARY KEY, v", true),
    ("k TEXT NOT NULL PRIMARY KEY, v", false),
    ("k INTEGER, v, PRIMARY KEY (k, v)", true),
    ("k TEXT PRIMARY KEY, v) WITHOUT ROWID --", false),
    (
        "k INTEGER, v INT, PRIMARY KEY (k, v)) WITHOUT ROWID --",
        false,
    ),
    ("k TEXT PRIMARY KEY, v INT) STRICT --", false),
    ("k INTEGER, v INT, PRIMARY KEY (k, v)) STRICT --", false),
];

#[tokio::test]
async fn the_model_agrees_with_sqlite() {
    let config = ConnectionConfig::sqlite_memory("keys");
    for (body, expected) in TABLES {
        let mut session = SqliteDriver::new().open_session(&config).await.unwrap();
        let create = format!("CREATE TABLE t ({body}\n)").replace("--\n)", "");
        let run = QueryOptions::default;
        session.execute(&create, run()).await.unwrap();
        let _ = session
            .execute("INSERT INTO t (k, v) VALUES (NULL, 1)", run())
            .await;
        let count = "SELECT count(*) FROM t WHERE k IS NULL";
        let Ok(ExecutionOutcome::Rows(rows)) = session.execute(count, run()).await else {
            panic!("{create}");
        };
        let stored = rows.rows.value(0, 0) == Some(DbValue::Int(1));
        assert_eq!(stored, expected, "SQLite: {create}");

        let model = session.read_schema().await.unwrap();
        let table = model.table(&QualifiedName::new("main", "t")).unwrap();
        let column = table.column("k").unwrap();
        let said = table.accepts_null(EngineKind::Sqlite, column);
        assert_eq!(said, expected, "model: {create}");
    }
}
