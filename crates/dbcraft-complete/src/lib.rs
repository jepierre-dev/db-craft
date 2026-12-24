//! Proposals to complete the SQL that is being written. Pure: it works on the text and on a
//! `SchemaModel` that somebody else has read, and never touches a database or the interface.
mod context;
mod cursor;
mod functions;
mod index;
mod matching;
mod names;
mod propose;
mod query;
mod resolve;
mod slot;
mod statements;
mod text;

use std::ops::Range;

pub use index::SchemaIndex;
pub use slot::IndexSlot;
pub use statements::Statements;

/// Enough for a list nobody reads to the end.
pub const DEFAULT_LIMIT: usize = 100;

#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// The whole text of the editor.
    pub sql: &'a str,
    /// Position in bytes. One that falls inside a character counts as its start.
    pub cursor: usize,
    /// Schemas whose objects need no qualifier, in order. If empty, `public` in PostgreSQL.
    /// SQLite looks in every attached database by itself.
    pub search_path: &'a [String],
    pub limit: usize,
}

impl<'a> Request<'a> {
    pub fn new(sql: &'a str, cursor: usize) -> Self {
        Self {
            sql,
            cursor,
            search_path: &[],
            limit: DEFAULT_LIMIT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Completions {
    /// Bytes of the text that the chosen proposal replaces.
    pub replace: Range<usize>,
    /// Best first.
    pub items: Vec<Proposal>,
    /// There were more than `limit`.
    pub truncated: bool,
    /// What is being written may well be a new name, such as an alias. The proposals are still
    /// right, but accepting one without the user choosing it would get in the way.
    pub may_be_new_name: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// Name to show, without quotes or qualifiers. A column whose name is in several tables, and
    /// a join condition, are shown as they are inserted.
    pub label: String,
    /// Text to insert.
    pub insert: String,
    /// Where the cursor goes, in bytes from the start of `insert`. It may be one more than its
    /// length, to go past a closing quote that was already there.
    pub caret: usize,
    pub kind: ProposalKind,
    /// Type, table or whatever helps to choose, in Spanish. It may be empty.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProposalKind {
    EnumValue,
    JoinCondition,
    Column,
    /// An alias or a table of this same statement, to go on with one of its columns.
    Source,
    Cte,
    Table,
    View,
    Schema,
    Type,
    Function,
    Keyword,
}

/// Proposals for the cursor. The same request always gives the same answer.
pub fn complete(index: &SchemaIndex, request: &Request) -> Completions {
    complete_known(index, request, &mut Statements::default())
}

/// The same answer as `complete`, sooner if `known` comes from a similar text.
pub fn complete_known(
    index: &SchemaIndex,
    request: &Request,
    known: &mut Statements,
) -> Completions {
    let Some(cursor) = cursor::locate(request.sql, request.cursor, index.engine(), known) else {
        return Completions::default();
    };
    propose::propose(index, request, &cursor)
}
