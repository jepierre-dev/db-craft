use crate::query::{is_from_clause, with_list};
use crate::text::{Span, Text};

/// Part of a statement, which decides what may come next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Clause {
    /// Inside parentheses, or something else without a structure of its own.
    Expression,
    With,
    Select,
    From,
    Join,
    On,
    Where,
    GroupBy,
    Having,
    OrderBy,
    Limit,
    Update,
    Set,
    Insert,
    Values,
    Conflict,
    Returning,
    Alter,
    Definition,
}

/// The clause a position belongs to, looking only at its own level.
pub(crate) fn clause(text: &Text, span: Span, position: usize) -> Clause {
    let mut clause = Clause::Expression;
    let (_, main) = with_list(text, span);
    if text.keyword(span.0) == "WITH" && position < main {
        return Clause::With;
    }
    let is_insert = matches!(text.keyword(main), "INSERT" | "REPLACE" | "MERGE");
    for i in text.level((main, position)) {
        let previous = text.keyword(i.wrapping_sub(1));
        clause = match text.keyword(i) {
            "SELECT" => Clause::Select,
            "FROM" if is_from_clause(text, i) && clause != Clause::Expression => Clause::From,
            "FROM" if text.keyword(main) == "DELETE" => Clause::From,
            "USING" if text.keyword(main) == "DELETE" => Clause::From,
            "JOIN" => Clause::Join,
            "ON" if text.keyword(i + 1) == "CONFLICT" => Clause::Conflict,
            "ON" if clause == Clause::Join => Clause::On,
            "WHERE" => Clause::Where,
            "GROUP" | "PARTITION" => Clause::GroupBy,
            "HAVING" => Clause::Having,
            "ORDER" => Clause::OrderBy,
            "LIMIT" | "OFFSET" | "FETCH" => Clause::Limit,
            "UPDATE" if previous == "DO" || previous == "FOR" => clause,
            "UPDATE" if i == main => Clause::Update,
            "SET" if matches!(clause, Clause::Update | Clause::Conflict) => Clause::Set,
            "SET" if clause == Clause::Alter => clause,
            "SET" if i == main => Clause::Limit,
            "INTO" if is_insert => Clause::Insert,
            "VALUES" => Clause::Values,
            "RETURNING" => Clause::Returning,
            "ALTER" if i == main => Clause::Alter,
            "CREATE" | "DROP" | "TRUNCATE" if i == main => Clause::Definition,
            "UNION" | "INTERSECT" | "EXCEPT" => Clause::Expression,
            // The columns of an `ON` never have a comma of their own.
            _ if clause == Clause::On && text.symbol(i) == "," => Clause::From,
            _ => clause,
        };
    }
    clause
}
