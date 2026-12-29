//! Another program that is writing, without depending on the speed of the computer.
use std::cell::RefCell;
use std::path::Path;

use rusqlite::Connection;

thread_local! {
    static WRITER: RefCell<Option<Connection>> = const { RefCell::new(None) };
}

/// Another connection takes the write lock, and ends as soon as `waits` is told to wait for it. If
/// nobody asks `waits`, it never ends.
pub fn write_until_waited_for(path: &Path, waits: &mut Connection) {
    let writer = Connection::open(path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    WRITER.set(Some(writer));
    let end = |_| {
        WRITER.take();
        true
    };
    waits.busy_handler(Some(end)).unwrap();
}

/// Whether somebody had to wait for it.
pub fn has_ended() -> bool {
    WRITER.with_borrow(Option::is_none)
}
