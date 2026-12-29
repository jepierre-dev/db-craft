use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;

use super::*;
use crate::domain::schema::{MigrationError, MigrationReport, MigrationRequest, SchemaModel};
use crate::domain::{MetadataNode, ObjectPath, RowPage, ServerInfo, TableDetails};
use crate::ports::CancelHandle;

/// Answers what was agreed to each statement, and that one row was changed to the rest.
struct Script {
    tx_state: TxState,
    ran: Vec<String>,
    cancelled: Vec<&'static str>,
}

#[async_trait]
impl DatabaseSession for Script {
    fn server_info(&self) -> &ServerInfo {
        unimplemented!()
    }

    fn tx_state(&self) -> TxState {
        self.tx_state
    }

    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        unimplemented!()
    }

    async fn list_children(
        &mut self,
        _: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError> {
        unimplemented!()
    }

    async fn table_details(&mut self, _: &ObjectPath) -> Result<TableDetails, DbError> {
        unimplemented!()
    }

    async fn read_schema(&mut self) -> Result<SchemaModel, DbError> {
        unimplemented!()
    }

    async fn apply_migration(
        &mut self,
        _: &MigrationRequest,
    ) -> Result<MigrationReport, MigrationError> {
        unimplemented!()
    }

    async fn execute(&mut self, sql: &str, _: QueryOptions) -> Result<ExecutionOutcome, DbError> {
        if let Some(i) = self.cancelled.iter().position(|c| *c == sql) {
            self.cancelled.remove(i);
            return Err(DbError::Cancelled);
        }
        self.ran.push(sql.to_string());
        Ok(ExecutionOutcome::Affected {
            rows_affected: 1,
            elapsed_ms: 0,
        })
    }

    async fn fetch_more(&mut self, _: u64, _: usize) -> Result<RowPage, DbError> {
        unimplemented!()
    }

    async fn end_read(&mut self) -> Result<(), DbError> {
        Ok(())
    }

    async fn close(self: Box<Self>) -> Result<(), DbError> {
        Ok(())
    }
}

/// Runs two edits. The engine loses the request that comes before step `cancelled_at`, and
/// stops the statements in `cancelled`.
async fn save(
    tx_state: TxState,
    cancelled_at: usize,
    cancelled: &[&'static str],
) -> (Result<usize, String>, Vec<String>) {
    let mut session = Script {
        tx_state,
        ran: Vec::new(),
        cancelled: cancelled.to_vec(),
    };
    let step = AtomicUsize::new(0);
    let is_cancelled = || step.fetch_add(1, Ordering::SeqCst) >= cancelled_at;
    let edits = ["first".to_string(), "second".to_string()];
    let result = apply_row_edits_unless(&mut session, &edits, &is_cancelled).await;
    (result.map_err(|e| e.to_string()), session.ran)
}

const NEVER: usize = usize::MAX;

#[tokio::test]
async fn a_request_that_the_engine_loses_still_stops_the_edits() {
    for (step, ran) in [(0, 0), (1, 1), (2, 2)] {
        let (result, log) = save(TxState::Idle, step, &[]).await;
        assert!(result.unwrap_err().contains("se canceló"));
        let mut expected = vec!["BEGIN", "first", "second"];
        expected.truncate(1 + ran);
        expected.push("ROLLBACK");
        assert_eq!(log, expected);
    }
    let (result, log) = save(TxState::Idle, NEVER, &["BEGIN"]).await;
    assert!(result.unwrap_err().contains("se canceló"));
    assert!(log.is_empty());
    let (result, log) = save(TxState::Idle, 3, &[]).await;
    assert_eq!(result, Ok(2));
    assert_eq!(log, ["BEGIN", "first", "second", "COMMIT"]);
}

#[tokio::test]
async fn a_request_that_stops_the_undoing_does_not_leave_it_halfway() {
    let insisting = ["second", "ROLLBACK", "ROLLBACK", "ROLLBACK"];
    let (result, log) = save(TxState::Idle, NEVER, &insisting).await;
    assert!(result.unwrap_err().contains("se canceló"));
    assert_eq!(log, ["BEGIN", "first", "ROLLBACK"]);

    let undo = "ROLLBACK TO SAVEPOINT dbcraft_apply";
    let release = "RELEASE SAVEPOINT dbcraft_apply";
    let (result, log) = save(TxState::InTransaction, NEVER, &[release, undo]).await;
    assert!(result.unwrap_err().contains("se canceló"));
    assert_eq!(log[3..], [undo, release]);
}
