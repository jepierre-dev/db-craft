use super::keywords::ends_expression;
use super::pieces::{Piece, PieceKind};

const INDENT: &str = "    ";

/// White space to write before a piece.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Break {
    Nothing,
    Space,
    Line(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clause {
    With,
    /// `SELECT`, `SET` and `VALUES`: one element per line when there are several.
    List,
    /// `WHERE`, `HAVING` and `ON`: one condition per line.
    Condition,
    Other,
}

/// What is open at a given moment: the statement itself or a pair of parentheses.
struct Level {
    /// Subqueries get their own lines. Function calls and lists stay in one.
    block: bool,
    indent: usize,
    /// Indentation of the line holding the opening parenthesis.
    outer: usize,
    clause: Clause,
    one_per_line: bool,
    /// Index of the first element of the list, when it goes on its own line.
    list_start: Option<usize>,
    in_between: bool,
    open_cases: usize,
}

impl Level {
    fn new(block: bool, indent: usize, outer: usize) -> Self {
        Self {
            block,
            indent,
            outer,
            clause: Clause::Other,
            one_per_line: false,
            list_start: None,
            in_between: false,
            open_cases: 0,
        }
    }
}

/// Writes one query, including its final semicolon and its comments.
pub(super) fn layout_statement(pieces: &[Piece<'_>], out: &mut String) {
    let code: Vec<Piece<'_>> = pieces.iter().filter(|p| !p.is_comment()).copied().collect();
    let first_in_script = out.is_empty();
    let mut levels = vec![Level::new(true, 0, 0)];
    let mut line_indent = 0;
    let mut n = 0;
    let mut comments: Vec<&Piece<'_>> = Vec::new();

    for piece in pieces {
        if piece.is_comment() {
            comments.push(piece);
            continue;
        }
        let mut before = if n == 0 {
            open_clause(&code, 0, &mut levels[0]);
            Break::Line(0)
        } else {
            break_before(&code, n, &mut levels, line_indent)
        };
        let lines_apart = piece.gap.contains('\n') || comments.iter().any(|c| c.gap.contains('\n'));
        let both_strings =
            n > 0 && piece.kind == PieceKind::String && code[n - 1].kind == PieceKind::String;
        if both_strings && lines_apart {
            // SQL joins two strings only when they are on different lines.
            before = Break::Line(line_indent);
        }
        let started = n > 0 || !first_in_script;
        before = write_comments(&comments, piece, before, started, &mut line_indent, out);
        let blank = n == 0 && comments.is_empty() && blank_line(piece.gap);
        write_break(before, blank, &mut line_indent, out);
        comments.clear();
        out.push_str(&piece.cased());
        n += 1;
    }
    // Comments after the last piece of a script without a final semicolon.
    for comment in comments {
        let apart = comment.gap.contains('\n');
        let before = if apart { Break::Line(0) } else { Break::Space };
        write_break(before, blank_line(comment.gap), &mut line_indent, out);
        out.push_str(comment.text);
    }
}

fn break_before(code: &[Piece<'_>], n: usize, levels: &mut Vec<Level>, line: usize) -> Break {
    let (previous, piece) = (&code[n - 1], &code[n]);
    let glued = piece.gap.is_empty();
    let keep = if glued { Break::Nothing } else { Break::Space };

    if previous.is_symbol("(") {
        let block = piece.keyword
            && piece.is_any_word(&["SELECT", "WITH", "VALUES", "INSERT", "UPDATE", "DELETE"]);
        let indent = if block { line + 1 } else { line };
        levels.push(Level::new(block, indent, line));
        if block {
            open_clause(code, n, last(levels));
            return Break::Line(indent);
        }
    }
    if piece.is_symbol(")") {
        let closed = if levels.len() > 1 { levels.pop() } else { None };
        return match closed {
            Some(level) if level.block => Break::Line(level.outer),
            _ => Break::Nothing,
        };
    }
    if piece.is_symbol(",") || piece.is_symbol(";") {
        return Break::Nothing;
    }

    let level = last(levels);
    if level.list_start == Some(n) {
        level.list_start = None;
        track_expression(piece, level);
        return Break::Line(level.indent + 1);
    }
    if level.block && open_clause(code, n, level) {
        let follows = previous.is_word("DELETE") && piece.is_word("FROM");
        return if follows {
            keep
        } else {
            Break::Line(level.indent)
        };
    }
    let new_condition = piece.keyword
        && piece.is_any_word(&["AND", "OR"])
        && level.block
        && level.clause == Clause::Condition
        && level.open_cases == 0
        && !level.in_between;
    track_expression(piece, level);
    if new_condition {
        return Break::Line(level.indent + 1);
    }
    if previous.is_symbol(",") {
        return match level.clause {
            Clause::With if level.block => Break::Line(level.indent),
            _ if level.one_per_line => Break::Line(level.indent + 1),
            _ => Break::Space,
        };
    }
    if previous.is_symbol("(") {
        return Break::Nothing;
    }
    keep
}

fn last(levels: &mut [Level]) -> &mut Level {
    levels.last_mut().expect("the first level is never closed")
}

fn track_expression(piece: &Piece<'_>, level: &mut Level) {
    if !piece.keyword {
        return;
    }
    if piece.is_word("CASE") {
        level.open_cases += 1;
    } else if piece.is_word("END") {
        level.open_cases = level.open_cases.saturating_sub(1);
    } else if piece.is_word("BETWEEN") {
        level.in_between = true;
    } else if piece.is_word("AND") {
        level.in_between = false;
    } else if piece.is_word("ON") {
        level.clause = Clause::Condition;
    }
}

/// Enters the clause starting at `n`, if there is one there.
fn open_clause(code: &[Piece<'_>], n: usize, level: &mut Level) -> bool {
    let Some(clause) = clause_at(code, n) else {
        return false;
    };
    level.clause = clause;
    level.in_between = false;
    level.one_per_line = clause == Clause::List && has_several_elements(code, n + 1);
    level.list_start = level.one_per_line.then(|| list_start(code, n + 1));
    true
}

fn clause_at(code: &[Piece<'_>], n: usize) -> Option<Clause> {
    let piece = &code[n];
    let previous = n.checked_sub(1).map(|i| &code[i]);
    let before = |words: &[&str]| previous.is_some_and(|p| p.is_any_word(words));
    let after = |words: &[&str]| code.get(n + 1).is_some_and(|p| p.is_any_word(words));
    if !piece.keyword {
        return None;
    }
    const JOIN_PREFIX: &[&str] = &[
        "NATURAL", "LEFT", "RIGHT", "FULL", "INNER", "CROSS", "OUTER",
    ];
    match piece.text.to_ascii_uppercase().as_str() {
        "WITH" => Some(Clause::With),
        "SELECT" => Some(Clause::List),
        "SET" => {
            let allowed = before(&["UPDATE"]) || previous.is_some_and(ends_expression);
            allowed.then_some(Clause::List)
        }
        "VALUES" => previous
            .is_none_or(|p| ends_expression(p) || p.is_symbol("("))
            .then_some(Clause::List),
        "FROM" => {
            let comparison = before(&["DISTINCT"])
                && n.checked_sub(2)
                    .is_some_and(|i| code[i].is_any_word(&["IS", "NOT"]));
            (!comparison).then_some(Clause::Other)
        }
        "WHERE" | "HAVING" => Some(Clause::Condition),
        "GROUP" | "ORDER" => after(&["BY"]).then_some(Clause::Other),
        "LIMIT" | "OFFSET" | "RETURNING" | "UNION" | "INTERSECT" | "EXCEPT" => Some(Clause::Other),
        "ON" => after(&["CONFLICT"]).then_some(Clause::Other),
        "JOIN" => (!before(JOIN_PREFIX)).then_some(Clause::Other),
        "NATURAL" | "LEFT" | "RIGHT" | "FULL" | "INNER" | "CROSS" => {
            let joins = after(&["JOIN", "OUTER", "LEFT", "RIGHT", "FULL", "INNER"]);
            (joins && !before(&["NATURAL"])).then_some(Clause::Other)
        }
        _ => None,
    }
}

fn has_several_elements(code: &[Piece<'_>], from: usize) -> bool {
    let mut depth = 0;
    for (n, piece) in code.iter().enumerate().skip(from) {
        if piece.is_symbol("(") {
            depth += 1;
        } else if piece.is_symbol(")") {
            depth -= 1;
            if depth < 0 {
                return false;
            }
        } else if depth == 0 {
            if piece.is_symbol(",") {
                return true;
            }
            if clause_at(code, n).is_some() {
                return false;
            }
        }
    }
    false
}

/// Skips `DISTINCT`, `ALL` and `DISTINCT ON (...)`.
fn list_start(code: &[Piece<'_>], from: usize) -> usize {
    let is = |n: usize, words: &[&str]| code.get(n).is_some_and(|p| p.is_any_word(words));
    if !is(from, &["DISTINCT", "ALL"]) {
        return from;
    }
    if !is(from + 1, &["ON"]) {
        return from + 1;
    }
    let mut depth = 0;
    for (n, piece) in code.iter().enumerate().skip(from + 2) {
        if piece.is_symbol("(") {
            depth += 1;
        } else if piece.is_symbol(")") {
            depth -= 1;
        }
        if depth == 0 {
            return n + 1;
        }
    }
    from + 1
}

/// Writes the comments before `piece` and returns the break that must follow them.
fn write_comments(
    comments: &[&Piece<'_>],
    piece: &Piece<'_>,
    before: Break,
    started: bool,
    line_indent: &mut usize,
    out: &mut String,
) -> Break {
    let Some(last) = comments.last() else {
        return before;
    };
    let indent = match before {
        Break::Line(indent) => indent,
        _ => *line_indent,
    };
    for (i, comment) in comments.iter().enumerate() {
        let after_line = i > 0 && comments[i - 1].kind == PieceKind::LineComment;
        let apart = after_line || comment.gap.contains('\n') || !started;
        let gap = if apart {
            Break::Line(indent)
        } else {
            Break::Space
        };
        write_break(gap, blank_line(comment.gap), line_indent, out);
        out.push_str(comment.text);
    }
    let own_line = last.kind == PieceKind::LineComment || piece.gap.contains('\n');
    match before {
        Break::Line(_) => before,
        _ if own_line => Break::Line(indent),
        _ => Break::Space,
    }
}

fn write_break(before: Break, blank: bool, line_indent: &mut usize, out: &mut String) {
    match before {
        Break::Nothing => {}
        Break::Space => out.push(' '),
        Break::Line(indent) => {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            if !out.is_empty() && blank {
                out.push('\n');
            }
            out.push_str(&INDENT.repeat(indent));
            *line_indent = indent;
        }
    }
}

fn blank_line(gap: &str) -> bool {
    gap.matches('\n').count() > 1
}
