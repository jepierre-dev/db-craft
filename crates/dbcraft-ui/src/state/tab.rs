use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use dbcraft_core::{
    split_statements, statement_at_offset, EngineKind, ExecutionOutcome, GridChangeSet, ObjectPath,
    TxState,
};
use dbcraft_storage::{ConsoleFile, SavedConsole};
use uuid::Uuid;

use egui::os::OperatingSystem;

use crate::state::large_text::is_large;
use crate::state::sql_file;
use crate::state::text_edit::floor_boundary;
use crate::state::{ResultView, Script};
use crate::theme::keys_on;

pub const DEFAULT_SQL: &str = "-- Escribe tu consulta SQL y pulsa Ctrl+Enter para ejecutar\n\
SELECT 'Bienvenido a DB Craft' AS mensaje, 1 AS version;";

/// It names the keys of the system, and the consoles of another one may have been copied here.
fn is_default(sql: &str) -> bool {
    let systems = [OperatingSystem::Windows, OperatingSystem::Mac];
    systems.iter().any(|os| sql == keys_on(*os, DEFAULT_SQL))
}

/// Unique in the whole app, so two texts can be told apart even if one replaces the other.
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_revision() -> u64 {
    NEXT_REVISION.fetch_add(1, Ordering::Relaxed)
}

/// Everything the autosave looks at. If it is the same, there is nothing new to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabMark {
    pub revision: u64,
    cursor: usize,
    title: String,
    connection_id: Option<Uuid>,
    file: Option<ConsoleFile>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BottomTab {
    Results,
    Structure,
    History,
    Messages,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunScope {
    /// The selection or, without one, the statement under the cursor.
    Current,
    /// Every statement of the console, in order.
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPos {
    pub row: usize,
    pub col: usize,
}

/// Identity of a connection at the time something ran, for history and result labels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionRef {
    pub id: Uuid,
    pub name: String,
    pub engine: EngineKind,
}

/// A statement being executed. Results are matched by `id`, so a late answer from a previous
/// connection or a closed run can never land on the wrong place.
pub struct Run {
    pub id: u64,
    pub sql: String,
    pub started: Instant,
    pub connection: ConnectionRef,
    pub source_table: Option<ObjectPath>,
    /// 1-based position within the statements launched together, and their total.
    pub step: (usize, usize),
}

pub struct QueryTab {
    pub id: Uuid,
    pub title: String,
    pub sql: String,
    /// Changes with every edit of `sql`. Whoever changes the text must call `touch`.
    pub revision: u64,
    /// Too long for colors and marks: the editor shows it plain.
    pub large: bool,
    /// Connection this console was last used with. Restoring it never connects.
    pub connection_id: Option<Uuid>,

    /// `.sql` file it was opened from or saved to, and whether they differ.
    pub file: Option<ConsoleFile>,
    pub modified: bool,
    pub saving: bool,
    pub save_again: bool,

    // Editor cursor, as byte offsets over `sql`
    pub cursor: usize,
    pub selection: Range<usize>,
    pub cursor_line: usize,
    pub cursor_col: usize,
    /// Whether the cursor is where it is seen. Without that, nothing that depends on it is run.
    pub cursor_is_sure: bool,

    pub run: Option<Run>,
    pub queue: VecDeque<String>,
    /// The statements launched together, of which `run` is one and `queue` the rest.
    pub script: Script,
    pub tx_state: TxState,

    pub last_result: Option<ExecutionOutcome>,
    pub last_error: Option<String>,
    pub result_id: u64,
    pub result_origin: Option<ConnectionRef>,

    /// Table this tab was opened for, and the exact SQL that lists it.
    pub preview: Option<(ObjectPath, String)>,
    /// Table the visible result comes from. Only then the grid can be edited.
    pub source_table: Option<ObjectPath>,
    pub changes: GridChangeSet,
    pub selected_cell: Option<CellPos>,
    pub edit_buffer: String,
    pub edit_is_null: bool,
    pub show_diff_modal: bool,
    pub view: ResultView,
}

impl QueryTab {
    pub fn new(title: impl Into<String>, sql: impl Into<String>) -> Self {
        let sql = sql.into();
        Self {
            id: Uuid::new_v4(),
            title: title.into(),
            large: is_large(sql.len(), false),
            sql,
            revision: next_revision(),
            connection_id: None,
            file: None,
            modified: false,
            saving: false,
            save_again: false,
            cursor: 0,
            selection: 0..0,
            cursor_line: 1,
            cursor_col: 1,
            cursor_is_sure: true,
            run: None,
            queue: VecDeque::new(),
            script: Script::start(TxState::Idle),
            tx_state: TxState::Idle,
            last_result: None,
            last_error: None,
            result_id: 0,
            result_origin: None,
            preview: None,
            source_table: None,
            changes: GridChangeSet::default(),
            selected_cell: None,
            edit_buffer: String::new(),
            edit_is_null: false,
            show_diff_modal: false,
            view: ResultView::default(),
        }
    }

    pub fn restored(saved: SavedConsole) -> Self {
        let mut tab = Self::new(saved.title, saved.sql);
        tab.id = saved.id;
        tab.cursor = floor_boundary(&tab.sql, saved.cursor);
        tab.selection = tab.cursor..tab.cursor;
        tab.connection_id = saved.connection_id;
        tab.set_file(saved.file);
        tab
    }

    pub fn to_saved(&self) -> SavedConsole {
        SavedConsole {
            id: self.id,
            title: self.title.clone(),
            sql: self.sql.clone(),
            cursor: self.cursor,
            connection_id: self.connection_id,
            file: self.file.clone(),
        }
    }

    pub fn mark(&self) -> TabMark {
        TabMark {
            revision: self.revision,
            cursor: self.cursor,
            title: self.title.clone(),
            connection_id: self.connection_id,
            file: self.file.clone(),
        }
    }

    /// Records that the text has changed.
    pub fn touch(&mut self) {
        self.revision = next_revision();
        self.large = is_large(self.sql.len(), self.large);
        self.modified = self
            .file
            .as_ref()
            .is_some_and(|file| sql_file::differs(&self.sql, file));
    }

    pub fn set_file(&mut self, file: Option<ConsoleFile>) {
        self.file = file;
        self.touch();
    }

    /// Title for the tab strip, with an asterisk while its file is out of date.
    pub fn label(&self) -> String {
        let mark = if self.modified { " *" } else { "" };
        format!("{}{mark}", self.title)
    }

    /// There is a text of the user here, so it deserves to be remembered.
    pub fn has_content(&self) -> bool {
        self.file.is_some() || !(self.sql.trim().is_empty() || is_default(&self.sql))
    }

    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    pub fn pending_changes(&self) -> usize {
        self.changes.updates.len()
            + self.changes.deleted_rows.len()
            + self.changes.inserted_rows.len()
    }

    /// Nothing here is worth keeping, so the tab can be reused to open something else.
    pub fn is_pristine(&self) -> bool {
        !self.has_content()
            && self.last_result.is_none()
            && self.last_error.is_none()
            && !self.is_running()
            && self.tx_state == TxState::Idle
    }

    /// Consequences of throwing away this tab's session, ready to show to the user.
    pub fn unsaved_work(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.tx_state != TxState::Idle {
            reasons.push(format!(
                "«{}» tiene una transacción abierta: se revertirá.",
                self.title
            ));
        }
        match self.pending_changes() {
            0 => {}
            n => reasons.push(format!(
                "«{}» tiene cambios sin aplicar ({n}): se perderán.",
                self.title
            )),
        }
        if self.is_running() {
            reasons.push(format!(
                "«{}» está ejecutando una consulta: se cancelará.",
                self.title
            ));
        }
        reasons
    }

    pub fn statements_to_run(&self, scope: RunScope, engine: EngineKind) -> Vec<String> {
        let owned = |sql: &str| {
            split_statements(sql, engine)
                .iter()
                .map(|s| s.sql.to_string())
                .collect::<Vec<_>>()
        };
        match scope {
            RunScope::All => owned(&self.sql),
            RunScope::Current => {
                let selected = owned(self.sql.get(self.selection.clone()).unwrap_or_default());
                if !selected.is_empty() {
                    return selected;
                }
                statement_at_offset(&self.sql, self.valid_cursor(), engine)
                    .map(|s| s.sql.to_string())
                    .into_iter()
                    .collect()
            }
        }
    }

    /// Byte range of the statement `Ctrl+Enter` would run.
    pub fn current_statement(&self, engine: EngineKind) -> Option<Range<usize>> {
        statement_at_offset(&self.sql, self.valid_cursor(), engine).map(|s| s.start..s.end)
    }

    pub fn insert_at_cursor(&mut self, snippet: &str) {
        let at = self.valid_cursor();
        let needs_space = !self.sql[..at].is_empty()
            && !self.sql[..at].ends_with([' ', '\n', '\t', '(', ',', '.']);
        let text = format!("{}{snippet}", if needs_space { " " } else { "" });
        self.sql.insert_str(at, &text);
        self.cursor = at + text.len();
        self.selection = self.cursor..self.cursor;
        self.touch();
    }

    /// Warning to show before replacing the rows that have a draft on top.
    pub fn lost_edits(&self) -> Option<String> {
        match self.pending_changes() {
            0 => None,
            n => Some(format!(
                "La tabla tiene cambios sin aplicar ({n}): se perderán."
            )),
        }
    }

    /// Notes that the read of the visible result is over. The rows stay.
    pub fn end_reading(&mut self, reason: &str) {
        let Some(ExecutionOutcome::Rows(rs)) = &mut self.last_result else {
            return;
        };
        if rs.more.take().is_some() {
            self.view.paging.stop(format!(
                "{reason} Se conservan las {} filas leídas; para ver el resto, vuelve a \
                 ejecutar la consulta.",
                rs.rows.len()
            ));
        }
    }

    /// Forgets everything tied to a connection that no longer exists. Results stay visible but
    /// can no longer be edited: the changes would be written to a different database.
    pub fn detach_from_connection(&mut self) {
        self.run = None;
        self.queue.clear();
        self.tx_state = TxState::Idle;
        self.end_reading("Se cerró la conexión.");
        self.preview = None;
        self.source_table = None;
        self.view.from_table = false;
        self.changes.clear();
        self.show_diff_modal = false;
    }

    /// The selection, always safe to slice the text with.
    pub fn valid_selection(&self) -> Range<usize> {
        let end = floor_boundary(&self.sql, self.selection.end);
        floor_boundary(&self.sql, self.selection.start.min(end))..end
    }

    fn valid_cursor(&self) -> usize {
        floor_boundary(&self.sql, self.cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(sql: &str) -> QueryTab {
        QueryTab::new("t", sql)
    }

    #[test]
    fn runs_the_statement_under_the_cursor_not_the_last_one() {
        let mut t = tab("SELECT 1;\nDELETE FROM users;");
        t.cursor = 3;
        assert_eq!(
            t.statements_to_run(RunScope::Current, EngineKind::Sqlite),
            ["SELECT 1"]
        );
        t.cursor = 15;
        assert_eq!(
            t.statements_to_run(RunScope::Current, EngineKind::Sqlite),
            ["DELETE FROM users"]
        );
        assert_eq!(
            t.statements_to_run(RunScope::All, EngineKind::Sqlite).len(),
            2
        );
    }

    #[test]
    fn a_selection_wins_over_the_cursor() {
        let mut t = tab("SELECT 1;\nSELECT 2;\nSELECT 3;");
        t.selection = 0..19;
        assert_eq!(
            t.statements_to_run(RunScope::Current, EngineKind::Sqlite),
            ["SELECT 1", "SELECT 2"]
        );
    }

    #[test]
    fn a_stale_cursor_never_splits_a_character() {
        let mut t = tab("ñ");
        t.cursor = 1;
        t.insert_at_cursor("x");
        assert_eq!(t.sql, "xñ");
        t.cursor = 900;
        assert!(!t
            .statements_to_run(RunScope::Current, EngineKind::Sqlite)
            .is_empty());
    }

    #[test]
    fn a_console_comes_back_as_it_was_and_unconnected() {
        let mut t = tab("SELECT 'ñ'");
        t.cursor = 11;
        t.connection_id = Some(Uuid::new_v4());
        let back = QueryTab::restored(t.to_saved());
        assert_eq!(back.to_saved(), t.to_saved());
        assert!(!back.is_running() && back.tx_state == TxState::Idle);

        let mut damaged = t.to_saved();
        damaged.cursor = 9;
        assert_eq!(QueryTab::restored(damaged).cursor, 8);
    }

    #[test]
    fn the_unsaved_mark_follows_the_file_and_not_the_edits() {
        let mut t = tab("a\n");
        t.set_file(Some(ConsoleFile {
            path: "x.sql".to_string(),
            bom: false,
            crlf: true,
            fingerprint: sql_file::fingerprint(b"a\r\n"),
        }));
        assert_eq!(t.label(), "t");
        t.sql.push('b');
        t.touch();
        assert_eq!(t.label(), "t *");
        t.sql.pop();
        t.touch();
        assert_eq!(t.label(), "t");
    }

    #[test]
    fn detaching_removes_every_way_to_write_to_the_new_connection() {
        let mut t = tab("");
        t.source_table = Some(ObjectPath::new(
            dbcraft_core::ObjectKind::Table,
            vec!["t".to_string()],
        ));
        t.changes.toggle_delete_row(0);
        t.tx_state = TxState::InTransaction;
        assert_eq!(t.unsaved_work().len(), 2);
        t.detach_from_connection();
        assert!(t.source_table.is_none() && t.unsaved_work().is_empty());
    }
}
