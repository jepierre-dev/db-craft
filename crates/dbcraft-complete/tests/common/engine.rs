//! Asks a real engine whether what is proposed is valid SQL.
use std::collections::BTreeSet;
use std::sync::Arc;

use dbcraft_complete::{Proposal, ProposalKind, SchemaIndex};
use dbcraft_core::{DatabaseSession, EngineKind, ExecutionOutcome, QueryOptions};

use crate::common::at;

pub type Session = Box<dyn DatabaseSession>;

pub async fn run(session: &mut Session, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

pub async fn column(session: &mut Session, sql: &str) -> BTreeSet<String> {
    let options = QueryOptions {
        max_rows: 100_000,
        ..QueryOptions::default()
    };
    let result = session.execute(sql, options).await;
    let ExecutionOutcome::Rows(rows) = result.unwrap() else {
        panic!("expected rows");
    };
    let values = (0..rows.rows.len()).filter_map(|i| rows.rows.value(i, 0));
    values.map(|v| v.display_compact().to_string()).collect()
}

/// What to check of the whole statement, besides the grammar up to the cursor.
pub enum Whole {
    All,
    Only(ProposalKind),
    Nothing,
}

/// Everything that went wrong, and how many proposals were tried.
#[derive(Default)]
pub struct Results {
    pub tried: usize,
    failures: Vec<String>,
}

impl Results {
    pub fn assert(self) {
        println!("{} proposals", self.tried);
        assert!(self.failures.is_empty(), "{}", self.failures.join("\n"));
    }

    /// Tries every proposal of a text with `|`.
    pub async fn check(
        &mut self,
        session: &mut Session,
        index: &SchemaIndex,
        path: &[String],
        marked: &str,
        whole: &Whole,
    ) {
        let (sql, found) = at(index, marked, path);
        assert!(!found.truncated && !found.items.is_empty(), "{marked}");
        self.tried += found.items.len();
        for item in &found.items {
            let start = format!("{}{}", &sql[..found.replace.start], item.insert);
            // A function is still waiting for its arguments.
            let is_waiting = item.caret < item.insert.len();
            let start = match is_waiting {
                true => start.trim_end_matches(')').to_string(),
                false => start,
            };
            let error = explain(session, &start).await;
            if let Some(error) = error.filter(|e| is_wrong_grammar(e)) {
                self.failures.push(format!("{start}\n   {error}"));
                continue;
            }
            let is_checked = match whole {
                Whole::All => item.kind != ProposalKind::Keyword,
                Whole::Only(kind) => item.kind == *kind,
                Whole::Nothing => false,
            };
            if is_checked && !is_waiting {
                let rest = &sql[found.replace.end..];
                let full = format!("{}{rest}", finish(index, path, &start, rest));
                if let Some(error) = explain(session, &full).await {
                    self.failures.push(format!("{full}\n   {error}"));
                }
            }
        }
    }
}

/// After `alias.` or `schema.`, goes on with the first thing proposed there.
fn finish(index: &SchemaIndex, path: &[String], start: &str, rest: &str) -> String {
    let mut written = start.to_string();
    while written.ends_with('.') {
        let (_, next) = at(index, &format!("{written}|{rest}"), path);
        let is_whole = |item: &&Proposal| item.caret == item.insert.len();
        let next = next.items.iter().find(is_whole);
        written += &next
            .unwrap_or_else(|| panic!("nothing after {written}"))
            .insert;
    }
    written
}

pub async fn explain(session: &mut Session, sql: &str) -> Option<String> {
    let sql = match sql.starts_with("explain") {
        true => sql.to_string(),
        false => format!("EXPLAIN {sql}"),
    };
    let result = session.execute(&sql, QueryOptions::default()).await;
    result.err().map(|e| format!("{e:?}"))
}

/// An unfinished statement is fine: only what cannot go on is wrong.
fn is_wrong_grammar(error: &str) -> bool {
    (error.contains("syntax error") && !error.contains("syntax error at end of input"))
        || error.contains("unrecognized token")
}

/// Labels of the functions that come with the engine.
pub fn builtins(engine: EngineKind) -> BTreeSet<String> {
    let index = SchemaIndex::build(Arc::new(dbcraft_core::domain::schema::SchemaModel::empty(
        engine,
    )));
    let mut names = BTreeSet::new();
    for sql in ["select |", "select * from |"] {
        let items = at(&index, sql, &[]).1.items.into_iter();
        let items = items.filter(|item| item.kind == ProposalKind::Function);
        names.extend(items.map(|item| item.label));
    }
    names
}
