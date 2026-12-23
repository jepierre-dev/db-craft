use std::collections::HashMap;
use std::time::{Duration, Instant};

use dbcraft_core::{CellRange, OpenRead, ParameterValue, SelectionSummary, TableQuery};

use crate::state::grid::GridState;
use crate::state::CellPos;

/// Reads shorter than this end so soon that announcing them would only be noise.
const WORTH_SHOWING: Duration = Duration::from_secs(10);

/// How the visible result is being looked at: position, selection and pages still to read.
#[derive(Default)]
pub struct ResultView {
    pub grid: GridState,
    /// Opposite corner of the selection. Without it only `QueryTab::selected_cell` is selected.
    pub anchor: Option<CellPos>,
    /// Cell whose value is in the editor of the inspector.
    pub inspected: Option<CellPos>,
    pub summary: SummaryState,
    pub paging: Paging,

    /// SQL that produced the result, or the error on screen.
    pub sql: String,
    /// The result lists a table, so the server can sort it and filter it.
    pub from_table: bool,
    pub query: TableQuery,
    pub filter_draft: String,
    /// In bytes, of the text box of the filter.
    pub filter_cursor: usize,
    /// SQL of `query` as the console shows it, with its `:name` parameters.
    pub shown: String,
    /// Values given to those parameters. Only here: the console, which is saved, has the names.
    pub values: HashMap<String, ParameterValue>,
}

/// A table about to be listed with some order and filter.
pub struct TableListing {
    pub query: TableQuery,
    pub values: HashMap<String, ParameterValue>,
    pub shown: String,
    /// `shown` with the values in place, which is what runs.
    pub sql: String,
}

impl ResultView {
    /// Forgets what only made sense for the previous rows.
    pub fn reset(&mut self) {
        self.grid = GridState::default();
        self.anchor = None;
        self.inspected = None;
        self.summary = SummaryState::default();
        self.paging = Paging::default();
    }
}

/// Selected rectangle between two corners.
pub fn selected_range(cell: CellPos, anchor: Option<CellPos>) -> CellRange {
    let anchor = anchor.unwrap_or(cell);
    CellRange {
        rows: cell.row.min(anchor.row)..cell.row.max(anchor.row) + 1,
        cols: cell.col.min(anchor.col)..cell.col.max(anchor.col) + 1,
    }
}

/// Reading of the rows that are not on screen yet.
#[derive(Default)]
pub struct Paging {
    /// Page on its way. An answer with another number is late and must be ignored.
    pub request: Option<u64>,
    /// The user asked for every row.
    pub all: bool,
    /// Why the rest cannot be read without running the query again.
    pub stopped: Option<String>,
    /// When the driver will end the read if nobody asks for rows, and after how long.
    expires: Option<(Instant, Duration)>,
}

impl Paging {
    /// Starts counting the idle time of a read.
    pub fn wait(&mut self, more: Option<OpenRead>) {
        self.request = None;
        self.expires = more
            .and_then(|read| read.idle_limit)
            .map(|limit| (Instant::now() + limit, limit));
    }

    /// Time left before the read ends, while nothing is being requested.
    pub fn time_left(&self) -> Option<Duration> {
        let (at, _) = self.expires.filter(|_| self.request.is_none())?;
        Some(at.saturating_duration_since(Instant::now()))
    }

    /// Idle time allowed to a read that holds locks in the server long enough to matter.
    pub fn holds_server(&self) -> Option<Duration> {
        let (_, limit) = self.expires?;
        (limit >= WORTH_SHOWING).then_some(limit)
    }

    pub fn stop(&mut self, reason: String) {
        *self = Self {
            stopped: Some(reason),
            ..Self::default()
        };
    }
}

/// What the status bar says about the selection, computed in the background.
#[derive(Default)]
pub struct SummaryState {
    /// Selection being computed. Only one at a time, however fast the mouse moves.
    pub pending: Option<SummaryKey>,
    pub ready: Option<(SummaryKey, Result<SelectionSummary, String>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryKey {
    pub result_id: u64,
    pub range: CellRange,
    /// Of the draft, whose values are the ones that count.
    pub revision: u64,
}

impl SummaryState {
    /// True if `wanted` has to be computed now.
    pub fn needs(&self, wanted: &SummaryKey) -> bool {
        self.pending.is_none() && self.ready.as_ref().is_none_or(|(key, _)| key != wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_is_the_same_from_either_corner() {
        let (a, b) = (CellPos { row: 5, col: 1 }, CellPos { row: 2, col: 3 });
        let range = selected_range(a, Some(b));
        assert_eq!(range, selected_range(b, Some(a)));
        assert_eq!((range.rows.clone(), range.cols.clone()), (2..6, 1..4));
        assert_eq!(selected_range(a, None).cells(), 1);
    }

    #[test]
    fn only_long_reads_are_announced_and_only_waiting_expires() {
        let mut paging = Paging::default();
        paging.wait(Some(OpenRead::new(Some(Duration::from_secs(2)))));
        assert!(paging.holds_server().is_none() && paging.time_left().is_some());
        paging.wait(Some(OpenRead::new(Some(Duration::from_secs(60)))));
        assert!(paging.holds_server().is_some());
        paging.request = Some(1);
        assert!(paging.time_left().is_none());
        paging.wait(Some(OpenRead::new(None)));
        assert!(paging.time_left().is_none());
    }
}
