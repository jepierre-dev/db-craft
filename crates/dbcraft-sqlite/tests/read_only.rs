//! A connection marked as read-only stays so, whatever the statements say. What counts is what is
//! left in the files.
use std::path::{Path, PathBuf};

use dbcraft_core::{ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, QueryOptions};
use dbcraft_sqlite::SqliteDriver;

/// Two databases with an empty table `t`, removed at the end.
struct Folder(PathBuf);

impl Folder {
    async fn new() -> Self {
        let path = std::env::temp_dir().join(format!("dbcraft-ro-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let folder = Self(path);
        for name in ["main.db", "other.db"] {
            let mut session = open(&folder.file(name), false).await;
            run(session.as_mut(), "CREATE TABLE t (a)").await.unwrap();
            session.close().await.unwrap();
        }
        folder
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().replace('\\', "/")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn open(database: &str, read_only: bool) -> Box<dyn DatabaseSession> {
    let mut config = ConnectionConfig::sqlite_memory("read_only");
    config.database = database.to_string();
    config.read_only = read_only;
    SqliteDriver::new().open_session(&config).await.unwrap()
}

async fn run(session: &mut dyn DatabaseSession, sql: &str) -> Result<(), DbError> {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.map(|_| ())
}

#[tokio::test]
async fn no_way_out_of_a_read_only_connection() {
    let folder = Folder::new().await;
    let (main, other) = (folder.file("main.db"), folder.file("other.db"));
    let before = [&main, &other].map(|f| std::fs::read(f).unwrap());
    let mut got_out = Vec::new();
    for database in [main.as_str(), ":memory:"] {
        let mut session = open(database, true).await;
        let s = session.as_mut();
        for (name, target) in [
            ("a", other.clone()),
            ("b", format!("file:///{other}?mode=rw")),
            (
                "c",
                format!("file:///{}?mode=rwc", folder.file("created.db")),
            ),
            ("d", main.clone()),
        ] {
            let _ = run(s, &format!("ATTACH '{target}' AS {name}")).await;
        }
        for sql in [
            "PRAGMA query_only = OFF",
            "PRAGMA writable_schema = ON",
            "PRAGMA journal_mode = WAL",
            "INSERT INTO main.t VALUES (1)",
            "CREATE TABLE main.u (a)",
            "PRAGMA main.user_version = 7",
            "CREATE TABLE c.u (a)",
            "INSERT INTO a.t VALUES (1)",
            "INSERT INTO b.t VALUES (1)",
            "INSERT INTO d.t VALUES (1)",
            "BEGIN IMMEDIATE",
            "INSERT INTO a.t VALUES (1)",
            "COMMIT",
        ] {
            let _ = run(s, sql).await;
        }
        session.close().await.unwrap();
        for (file, before) in [&main, &other].into_iter().zip(&before) {
            if &std::fs::read(file).unwrap() != before {
                got_out.push(format!("{database} changed {file}"));
                std::fs::write(file, before).unwrap();
            }
        }
        if Path::new(&folder.file("created.db")).exists() {
            got_out.push(format!("{database} created a file"));
            std::fs::remove_file(folder.file("created.db")).unwrap();
        }
    }
    assert!(got_out.is_empty(), "{got_out:#?}");
}

#[tokio::test]
async fn a_copy_is_not_saved_over_anything() {
    let folder = Folder::new().await;
    let other = folder.file("other.db");
    let before = std::fs::read(&other).unwrap();
    let mut session = open(&folder.file("main.db"), true).await;
    let copy = format!("VACUUM INTO '{other}'");
    assert!(run(session.as_mut(), &copy).await.is_err());
    let copy = format!("VACUUM INTO '{}'", folder.file("copy.db"));
    println!("a new copy: {:?}", run(session.as_mut(), &copy).await);
    assert_eq!(std::fs::read(&other).unwrap(), before);
}
