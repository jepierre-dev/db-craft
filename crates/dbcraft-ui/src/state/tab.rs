use dbcraft_core::{ExecutionOutcome, GridChangeSet, ObjectPath, TxState};
use uuid::Uuid;

pub const DEFAULT_SQL: &str = "-- Escribe tu consulta SQL y pulsa Ctrl+Enter para ejecutar\n\
SELECT 'Bienvenido a DB Craft' AS mensaje, 1 AS version;";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BottomTab {
    Results,
    Structure,
    History,
    Messages,
}

#[derive(Clone, Debug)]
pub struct SelectedCell {
    pub row_idx: usize,
    pub col_idx: usize,
    pub col_name: String,
    pub col_type: String,
    pub value: String,
    pub is_null: bool,
}

pub struct QueryTab {
    pub id: Uuid,
    pub title: String,
    pub sql: String,
    pub last_executed_sql: Option<String>,
    pub is_running: bool,
    pub tx_state: TxState,
    pub last_result: Option<ExecutionOutcome>,
    pub last_error: Option<String>,
    pub selected_cell: Option<SelectedCell>,
    pub source_table: Option<ObjectPath>,
    pub changes: GridChangeSet,
    pub edit_buffer: String,
    pub edit_is_null: bool,
    pub show_diff_modal: bool,
    pub cursor_line: usize,
    pub cursor_col: usize,
}

impl QueryTab {
    pub fn new(index: usize, sql: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            title: format!("Consola {index}"),
            sql: sql.into(),
            last_executed_sql: None,
            is_running: false,
            tx_state: TxState::Idle,
            last_result: None,
            last_error: None,
            selected_cell: None,
            source_table: None,
            changes: GridChangeSet::default(),
            edit_buffer: String::new(),
            edit_is_null: false,
            show_diff_modal: false,
            cursor_line: 1,
            cursor_col: 1,
        }
    }
}
