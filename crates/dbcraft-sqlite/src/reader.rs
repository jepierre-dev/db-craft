use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::{
    tokenize_for, CellRef, ColumnMeta, DbError, EngineKind, ExecutionOutcome, OpenRead,
    QueryOptions, ResultSet, RowPage, RowSpace, RowStoreBuilder, TokenKind,
};
use rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
use rusqlite::{types::ValueRef, Connection, Row, Rows, Statement};
use tokio::sync::oneshot;

use crate::session::{map_sqlite_err, WorkerCommand};

/// Outside WAL mode an open statement stops everybody else from writing to the file, so it is
/// only kept while pages are being requested one after the other.
const RELEASE_AFTER: Duration = Duration::from_secs(2);

type OutcomeReply = oneshot::Sender<Result<ExecutionOutcome, DbError>>;

/// Where a read stopped, to go on by running the query again and skipping what was read.
pub(crate) struct PausedRead {
    pub id: u64,
    sql: String,
    space: Arc<RowSpace>,
    rows_read: usize,
    /// Of every row handed over: if they are not the same again, the data changed.
    fingerprint: DefaultHasher,
}

/// How a read ended, and the command that ended it if there was one.
#[derive(Default)]
pub(crate) struct ReadEnd {
    pub paused: Option<PausedRead>,
    pub next: Option<WorkerCommand>,
}

struct Reader<'a> {
    conn: &'a Connection,
    commands: &'a Receiver<WorkerCommand>,
    read: PausedRead,
    repeatable: bool,
}

/// Answers a query with its first page, and with the following ones while they are requested.
pub(crate) fn start(
    conn: &Connection,
    commands: &Receiver<WorkerCommand>,
    mut stmt: Statement<'_>,
    sql: String,
    options: QueryOptions,
    reply: OutcomeReply,
    note_tx_state: impl Fn(),
) -> ReadEnd {
    let started = Instant::now();
    let columns = column_metadata(&stmt);
    let writes = !stmt.readonly();
    let keep_open = options.keep_open.is_some() && !writes;
    let repeatable = !depends_on_the_moment(&sql);
    let mut reader = Reader {
        conn,
        commands,
        read: PausedRead {
            id: 0,
            sql,
            space: options.space,
            rows_read: 0,
            fingerprint: DefaultHasher::new(),
        },
        repeatable,
    };
    let mut rows = match stmt.query([]) {
        Ok(rows) => rows,
        Err(err) => {
            note_tx_state();
            let _ = reply.send(Err(map_sqlite_err(err)));
            return ReadEnd::default();
        }
    };
    let page = reader
        .advance(&mut rows)
        .and_then(|()| reader.page(&mut rows, options.max_rows.max(1)));
    // SQLite can still reject the whole statement after its last row, and only says so there.
    let page = if writes {
        let ended = reader.discard_the_rest(&mut rows);
        ended.and(page).map_err(DbError::after_a_done_write)
    } else {
        page
    };
    let mut page = match page {
        Ok(page) => page,
        Err(err) => {
            drop(rows);
            note_tx_state();
            let _ = reply.send(Err(err));
            return ReadEnd::default();
        }
    };
    if page.truncated && keep_open {
        // Waiting costs nothing if the query can be repeated.
        let open = OpenRead::new((!repeatable).then_some(RELEASE_AFTER));
        reader.read.id = open.id;
        page.more = Some(open);
    }
    // `INSERT ... RETURNING` is saved when its statement ends, which must be before answering.
    let open_rows = page.more.is_some().then_some(rows);
    note_tx_state();
    let _ = reply.send(Ok(ExecutionOutcome::Rows(ResultSet {
        columns,
        rows: page.rows,
        elapsed_ms: started.elapsed().as_millis(),
        truncated: page.truncated,
        more: page.more,
    })));
    match open_rows {
        Some(rows) => reader.serve(rows),
        None => ReadEnd::default(),
    }
}

/// Goes on with a read that had released its statement.
pub(crate) fn resume(
    conn: &Connection,
    commands: &Receiver<WorkerCommand>,
    read: PausedRead,
    max_rows: usize,
    reply: oneshot::Sender<Result<RowPage, DbError>>,
) -> ReadEnd {
    let sql = read.sql.clone();
    let mut reader = Reader {
        conn,
        commands,
        read,
        repeatable: true,
    };
    let mut stmt = match conn.prepare(&sql) {
        Ok(stmt) => stmt,
        Err(err) => {
            let _ = reply.send(Err(map_sqlite_err(err)));
            return ReadEnd::default();
        }
    };
    let mut rows = match stmt.query([]) {
        Ok(rows) => rows,
        Err(err) => {
            let _ = reply.send(Err(map_sqlite_err(err)));
            return ReadEnd::default();
        }
    };
    let page = reader
        .skip_read_rows(&mut rows)
        .and_then(|()| reader.page(&mut rows, max_rows));
    let go_on = matches!(&page, Ok(page) if page.more.is_some());
    let _ = reply.send(page);
    if go_on {
        reader.serve(rows)
    } else {
        ReadEnd::default()
    }
}

impl Reader<'_> {
    fn advance(&self, rows: &mut Rows<'_>) -> Result<(), DbError> {
        rows.advance().map_err(map_sqlite_err)
    }

    fn discard_the_rest(&self, rows: &mut Rows<'_>) -> Result<(), DbError> {
        while rows.get().is_some() {
            self.advance(rows)?;
        }
        Ok(())
    }

    /// Reads a page starting at the current row, and leaves `rows` at the one after it.
    fn page(&mut self, rows: &mut Rows<'_>, max_rows: usize) -> Result<RowPage, DbError> {
        let width = rows.as_ref().map_or(0, Statement::column_count);
        let mut builder = RowStoreBuilder::new(width, Arc::clone(&self.read.space));
        while let Some(row) = rows.get() {
            if builder.len() == max_rows {
                break;
            }
            hash_row(&mut self.read.fingerprint, row, width)?;
            for idx in 0..width {
                push_cell(&mut builder, row.get_ref(idx).map_err(map_sqlite_err)?);
            }
            builder.end_row()?;
            self.advance(rows)?;
        }
        self.read.rows_read += builder.len();
        let truncated = rows.get().is_some();
        let more = OpenRead {
            id: self.read.id,
            idle_limit: (!self.repeatable).then_some(RELEASE_AFTER),
        };
        Ok(RowPage {
            rows: builder.finish()?,
            truncated,
            more: (truncated && self.read.id != 0).then_some(more),
        })
    }

    fn skip_read_rows(&mut self, rows: &mut Rows<'_>) -> Result<(), DbError> {
        let width = rows.as_ref().map_or(0, Statement::column_count);
        let mut fingerprint = DefaultHasher::new();
        self.advance(rows)?;
        for _ in 0..self.read.rows_read {
            let Some(row) = rows.get() else {
                return Err(data_changed());
            };
            hash_row(&mut fingerprint, row, width)?;
            self.advance(rows)?;
        }
        if fingerprint.finish() != self.read.fingerprint.finish() {
            return Err(data_changed());
        }
        Ok(())
    }

    /// Hands over pages until there are no more, another command arrives or nobody asks.
    fn serve(mut self, mut rows: Rows<'_>) -> ReadEnd {
        loop {
            match self.commands.recv_timeout(RELEASE_AFTER) {
                // Somebody cancelled what came before, such as a read of the schema. SQLite only
                // forgets it when no statement is open, and would stop this command instead.
                Ok(command) if self.conn.is_interrupted() => {
                    return ReadEnd {
                        paused: self.repeatable.then_some(self.read),
                        next: Some(command),
                    }
                }
                Ok(WorkerCommand::FetchMore {
                    id,
                    max_rows,
                    reply,
                }) if id == self.read.id => {
                    let page = self.page(&mut rows, max_rows.max(1));
                    let go_on = matches!(&page, Ok(page) if page.more.is_some());
                    let _ = reply.send(page);
                    if !go_on {
                        return ReadEnd::default();
                    }
                }
                // Looking at the schema does not disturb the read.
                Ok(command) => match command.answer_introspection(self.conn) {
                    None => {}
                    Some(command) => {
                        return ReadEnd {
                            paused: self.repeatable.then_some(self.read),
                            next: Some(command),
                        }
                    }
                },
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    return ReadEnd {
                        paused: self.repeatable.then_some(self.read),
                        next: None,
                    }
                }
            }
        }
    }
}

fn data_changed() -> DbError {
    DbError::Query(
        "los datos cambiaron desde que se ejecutó la consulta, y las filas nuevas no encajarían \
         con las que ya ves"
            .to_string(),
    )
}

fn column_metadata(stmt: &Statement<'_>) -> Vec<ColumnMeta> {
    stmt.columns()
        .map(|col| ColumnMeta {
            name: col.name().to_string(),
            data_type: col.decl_type().unwrap_or_default().to_string(),
            nullable: true,
            is_primary_key: false,
            default_value: None,
        })
        .collect()
}

fn push_cell(builder: &mut RowStoreBuilder, value: ValueRef<'_>) {
    match value {
        ValueRef::Null => builder.push(CellRef::Null),
        ValueRef::Integer(i) => builder.push(CellRef::Int(i)),
        ValueRef::Real(f) => builder.push(CellRef::Float(f)),
        ValueRef::Text(bytes) => builder.push(CellRef::Text(&String::from_utf8_lossy(bytes))),
        ValueRef::Blob(bytes) => builder.push(CellRef::Bytes(bytes)),
    }
}

fn hash_row(hasher: &mut DefaultHasher, row: &Row<'_>, width: usize) -> Result<(), DbError> {
    for idx in 0..width {
        match row.get_ref(idx).map_err(map_sqlite_err)? {
            ValueRef::Null => hasher.write_u8(0),
            ValueRef::Integer(i) => {
                hasher.write_u8(1);
                hasher.write_i64(i);
            }
            ValueRef::Real(f) => {
                hasher.write_u8(2);
                hasher.write_u64(f.to_bits());
            }
            ValueRef::Text(bytes) => hash_bytes(hasher, 3, bytes),
            ValueRef::Blob(bytes) => hash_bytes(hasher, 4, bytes),
        }
    }
    Ok(())
}

fn hash_bytes(hasher: &mut DefaultHasher, tag: u8, bytes: &[u8]) {
    hasher.write_u8(tag);
    hasher.write_usize(bytes.len());
    hasher.write(bytes);
}

/// True if the query calls something that changes between executions, such as `random()`.
/// Functions hidden in a view are not seen here: the fingerprint of the rows catches them.
fn depends_on_the_moment(sql: &str) -> bool {
    const CALLS: &[&str] = &[
        "random",
        "randomblob",
        "date",
        "time",
        "datetime",
        "julianday",
        "strftime",
        "unixepoch",
        "timediff",
        "changes",
        "total_changes",
        "last_insert_rowid",
    ];
    const KEYWORDS: &[&str] = &["CURRENT_DATE", "CURRENT_TIME", "CURRENT_TIMESTAMP"];
    let tokens = tokenize_for(sql, EngineKind::Sqlite);
    tokens.iter().enumerate().any(|(idx, token)| {
        let called = tokens.get(idx + 1).is_some_and(|t| t.is_symbol(sql, "("));
        // SQLite also accepts a quoted function name.
        let name = token.text(sql).trim_matches(['"', '`', '[', ']']);
        token.kind != TokenKind::StringLiteral
            && (KEYWORDS.iter().any(|k| token.is_word(sql, k))
                || called && CALLS.iter().any(|c| name.eq_ignore_ascii_case(c)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_queries_that_cannot_be_repeated() {
        for sql in [
            "SELECT * FROM t ORDER BY RANDOM()",
            "SELECT current_timestamp",
            "SELECT \"random\" ()",
            "SELECT date('now')",
        ] {
            assert!(depends_on_the_moment(sql), "{sql}");
        }
        for sql in ["SELECT date, time FROM t", "SELECT 'random()'"] {
            assert!(!depends_on_the_moment(sql), "{sql}");
        }
    }
}
