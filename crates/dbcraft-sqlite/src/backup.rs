use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};

/// Between two groups of pages it checks whether the user has cancelled.
const PAGES_PER_STEP: i32 = 2_000;

/// Copies a database next to its file and returns the path of the copy, or `None` if it only
/// exists in memory. `conn` may be in the middle of a write transaction that has not changed
/// anything yet, which keeps everybody else from writing meanwhile.
pub(crate) fn back_up(conn: &Connection, schema: &str) -> Result<Option<String>, String> {
    let file: Option<String> = conn
        .query_row(
            "SELECT file FROM pragma_database_list WHERE name = ?1",
            [schema],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let Some(file) = file.filter(|f| !f.is_empty()) else {
        return Ok(None);
    };
    let stamp: String = conn
        .query_row(
            "SELECT strftime('%Y%m%d-%H%M%S', 'now', 'localtime')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let target = reserve(&file, &stamp).map_err(|e| e.to_string())?;
    if let Err(error) = copy(conn, Path::new(&file), &target) {
        // It is ours: nobody could have created it before.
        let _ = std::fs::remove_file(&target);
        return Err(error);
    }
    Ok(Some(target.to_string_lossy().into_owned()))
}

/// Creates an empty file with a name nobody had.
fn reserve(file: &str, stamp: &str) -> std::io::Result<PathBuf> {
    let mut attempt = 1;
    loop {
        let suffix = match attempt {
            1 => String::new(),
            n => format!("-{n}"),
        };
        let path = PathBuf::from(format!("{file}.bak-{stamp}{suffix}"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => attempt += 1,
            Err(error) => return Err(error),
        }
    }
}

/// SQLite cannot copy from a connection that holds the write lock, but it can from another one.
fn copy(conn: &Connection, file: &Path, target: &Path) -> Result<(), String> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let source = Connection::open_with_flags(file, flags).map_err(|e| e.to_string())?;
    let mut copy = Connection::open(target).map_err(|e| e.to_string())?;
    // SQLite only remembers an interruption while a statement is running.
    let mut running = conn
        .prepare("SELECT 1 UNION ALL SELECT 2")
        .map_err(|e| e.to_string())?;
    let mut rows = running.query([]).map_err(|e| e.to_string())?;
    rows.next().map_err(|e| e.to_string())?;

    let backup = Backup::new(&source, &mut copy).map_err(|e| e.to_string())?;
    let mut waits = 0;
    loop {
        if conn.is_interrupted() {
            return Err("cancelada por el usuario".to_string());
        }
        match backup.step(PAGES_PER_STEP).map_err(|e| e.to_string())? {
            StepResult::Done => return Ok(()),
            StepResult::More => {}
            _ if waits < 50 => {
                waits += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => return Err("otro programa tiene bloqueado el archivo".to_string()),
        }
    }
}
