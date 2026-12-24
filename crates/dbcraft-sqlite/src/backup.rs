use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};

use crate::cancellation::Operation;

/// Between two groups of pages it checks whether the user has cancelled.
const PAGES_PER_STEP: i32 = 2_000;

/// Copies a database next to its file and returns the path of the copy, or `None` if it only
/// exists in memory. `conn` may be in the middle of a write transaction that has not changed
/// anything yet, which keeps everybody else from writing meanwhile.
pub(crate) fn back_up(
    conn: &Connection,
    schema: &str,
    operation: &Operation,
) -> Result<Option<String>, String> {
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
    let unfinished = reserve(&format!("{file}.bak-{stamp}")).map_err(|e| e.to_string())?;
    let written = copy(Path::new(&file), &unfinished, operation)
        .and_then(|()| publish(&unfinished, &file, &stamp).map_err(|e| e.to_string()));
    if written.is_err() {
        // It is ours: nobody could have created it before.
        let _ = std::fs::remove_file(&unfinished);
    }
    written.map(|target| Some(target.to_string_lossy().into_owned()))
}

/// Creates the empty file where the copy is written, with a name nobody had.
fn reserve(name: &str) -> std::io::Result<PathBuf> {
    let mut attempt = 1;
    loop {
        let path = PathBuf::from(format!("{name}.{attempt}.incompleto"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => attempt += 1,
            Err(error) => return Err(error),
        }
    }
}

/// Gives a finished copy its name, one that nobody had. Until then, whatever happens to the
/// program or the computer, nothing looks like a backup without being a whole one.
fn publish(unfinished: &Path, file: &str, stamp: &str) -> std::io::Result<PathBuf> {
    OpenOptions::new()
        .write(true)
        .open(unfinished)?
        .sync_all()?;
    let mut attempt = 1;
    loop {
        let suffix = match attempt {
            1 => String::new(),
            n => format!("-{n}"),
        };
        let target = PathBuf::from(format!("{file}.bak-{stamp}{suffix}"));
        match rename_new(unfinished, &target) {
            Ok(()) => return Ok(target),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => attempt += 1,
            Err(error) => return Err(error),
        }
    }
}

/// Renames without ever replacing: a plain rename would write over another file.
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(from, to) {
        // The copy is already safe under its name, so a leftover does not make it fail.
        Ok(()) => {
            let _ = std::fs::remove_file(from);
            Ok(())
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(error),
        // Some disks, such as USB sticks in exFAT, have no second names.
        Err(_) if to.try_exists()? => Err(ErrorKind::AlreadyExists.into()),
        Err(_) => std::fs::rename(from, to),
    }
}

/// SQLite cannot copy from a connection that holds the write lock, but it can from another one.
fn copy(file: &Path, target: &Path, operation: &Operation) -> Result<(), String> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let source = Connection::open_with_flags(file, flags).map_err(|e| e.to_string())?;
    let mut copy = Connection::open(target).map_err(|e| e.to_string())?;
    let backup = Backup::new(&source, &mut copy).map_err(|e| e.to_string())?;
    let mut waits = 0;
    loop {
        operation
            .check()
            .map_err(|_| "cancelada por el usuario".to_string())?;
        match backup.step(PAGES_PER_STEP).map_err(|e| e.to_string())? {
            StepResult::Done => break,
            StepResult::More => {}
            _ if waits < 50 => {
                waits += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => return Err("otro programa tiene bloqueado el archivo".to_string()),
        }
    }
    drop(backup);
    copy.close().map_err(|(_, e)| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::cancellation::Cancellation;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("dbcraft-backup-{}-{name}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn names(&self) -> Vec<String> {
            names(&self.0)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(dir).unwrap();
        let mut names: Vec<_> = entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn database(folder: &Folder) -> (Connection, Arc<Cancellation>) {
        let conn = Connection::open(folder.0.join("a.db")).unwrap();
        conn.execute_batch("CREATE TABLE t (n int); INSERT INTO t VALUES (7)")
            .unwrap();
        let cancellation = Arc::new(Cancellation::new(conn.get_interrupt_handle()));
        (conn, cancellation)
    }

    #[test]
    fn a_copy_has_the_name_of_a_backup_only_when_it_is_whole() {
        let folder = Folder::new("whole");
        let (conn, cancellation) = database(&folder);
        let mut operation = cancellation.begin();
        // `before_check` asks for something that can be sent to another thread.
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (dir, noted) = (folder.0.clone(), Arc::clone(&seen));
        operation.before_check = Some(Box::new(move || noted.lock().unwrap().extend(names(&dir))));
        let made = back_up(&conn, "main", &operation).unwrap().unwrap();

        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|n| n == "a.db"));
        assert!(seen
            .iter()
            .all(|n| !n.contains(".bak-") || n.ends_with(".incompleto")));
        assert_eq!(folder.names().len(), 2, "nothing else is left behind");
        let copy = Connection::open(made).unwrap();
        let n: i64 = copy.query_row("SELECT n FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 7);
    }

    #[test]
    fn a_cancelled_copy_leaves_nothing() {
        let folder = Folder::new("cancelled");
        let (conn, cancellation) = database(&folder);
        let mut operation = cancellation.begin();
        operation.before_check = Some(Box::new(move || cancellation.request()));
        assert!(back_up(&conn, "main", &operation).is_err());
        assert_eq!(folder.names(), ["a.db"]);
    }

    #[test]
    fn publishing_never_replaces_a_file() {
        let folder = Folder::new("names");
        let file = folder.0.join("a.db").to_string_lossy().into_owned();
        let unfinished = folder.0.join("nueva");
        for (content, name) in [("1", "a.db.bak-hoy"), ("2", "a.db.bak-hoy-2")] {
            std::fs::write(&unfinished, content).unwrap();
            let made = publish(&unfinished, &file, "hoy").unwrap();
            assert_eq!(made, folder.0.join(name));
        }
        assert_eq!(folder.names(), ["a.db.bak-hoy", "a.db.bak-hoy-2"]);
        let first = std::fs::read(folder.0.join("a.db.bak-hoy")).unwrap();
        assert_eq!(first, b"1");
    }
}
