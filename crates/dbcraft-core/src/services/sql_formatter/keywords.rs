use super::pieces::{Piece, PieceKind};

/// Words that can hardly be a name, sorted. The rest are only recognised by their context, so a
/// column called `key` or `first` keeps the case it was written in.
const RESERVED: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "AND",
    "AS",
    "BETWEEN",
    "CASE",
    "CHECK",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "DEFAULT",
    "DELETE",
    "DISTINCT",
    "DROP",
    "ELSE",
    "EXCEPT",
    "EXISTS",
    "FOREIGN",
    "FROM",
    "FULL",
    "GROUP",
    "HAVING",
    "ILIKE",
    "IN",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "LEFT",
    "LIKE",
    "LIMIT",
    "NATURAL",
    "NOT",
    "NULL",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "PRIMARY",
    "REFERENCES",
    "RETURNING",
    "RIGHT",
    "SELECT",
    "SET",
    "TABLE",
    "THEN",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USING",
    "VALUES",
    "WHEN",
    "WHERE",
];

/// Statements that can follow `AS`, where any other word is an alias.
const AFTER_AS: &[&str] = &[
    "SELECT", "WITH", "VALUES", "INSERT", "UPDATE", "DELETE", "NOT", "TABLE",
];

pub(super) fn mark(pieces: &mut [Piece<'_>]) {
    let code: Vec<usize> = (0..pieces.len())
        .filter(|&i| !pieces[i].is_comment())
        .collect();
    let mut open_cases = 0usize;
    for (n, &i) in code.iter().enumerate() {
        let previous = n.checked_sub(1).map(|n| pieces[code[n]]);
        let next = code.get(n + 1).map(|&i| pieces[i]);
        // A comment in between separates as much as a space does.
        let glued = Glued {
            before: i > 0 && !pieces[i - 1].is_comment() && pieces[i].gap.is_empty(),
            after: pieces
                .get(i + 1)
                .is_some_and(|p| !p.is_comment() && p.gap.is_empty()),
        };
        let keyword = is_keyword(
            previous.as_ref(),
            &pieces[i],
            next.as_ref(),
            glued,
            open_cases > 0,
        );
        if keyword && pieces[i].is_word("CASE") {
            open_cases += 1;
        } else if keyword && pieces[i].is_word("END") {
            open_cases -= 1;
        }
        pieces[i].keyword = keyword;
    }
}

/// Whether a word touches the pieces around it.
struct Glued {
    before: bool,
    after: bool,
}

fn is_keyword(
    previous: Option<&Piece<'_>>,
    word: &Piece<'_>,
    next: Option<&Piece<'_>>,
    glued: Glued,
    in_case: bool,
) -> bool {
    if word.kind != PieceKind::Word {
        return false;
    }
    // Part of something longer: `t.order`, `:from`, `@set`, `u&'...'`.
    let glued_before = glued.before
        && previous.is_some_and(|p| {
            p.kind != PieceKind::Symbol
                || !["(", ")", ",", ";", "=", "<", ">", "+", "-", "*", "/"].contains(&p.text)
        });
    let glued_after = glued.after && next.is_some_and(|n| n.is_symbol("."));
    if glued_before || glued_after {
        return false;
    }
    let before = |words: &[&str]| previous.is_some_and(|p| p.is_any_word(words));
    let after = |words: &[&str]| next.is_some_and(|n| n.is_any_word(words));
    if before(&["AS"]) && previous.is_some_and(|p| p.keyword) {
        return word.is_any_word(AFTER_AS);
    }
    let upper = word.text.to_ascii_uppercase();
    if RESERVED.binary_search(&upper.as_str()).is_ok() {
        return true;
    }
    let opens_paren = next.is_some_and(|n| n.is_symbol("("));
    match upper.as_str() {
        "BY" => before(&["GROUP", "ORDER", "PARTITION"]),
        "PARTITION" => after(&["BY"]),
        "KEY" => before(&["PRIMARY", "FOREIGN"]),
        "WITH" => previous.is_none_or(|p| p.is_symbol(";") || p.is_symbol("(")),
        "RECURSIVE" => before(&["WITH"]),
        "END" => in_case,
        "ASC" | "DESC" | "OFFSET" => previous.is_some_and(ends_expression),
        "OVER" | "FILTER" => opens_paren && previous.is_some_and(|p| p.is_symbol(")")),
        "NULLS" => after(&["FIRST", "LAST"]),
        "FIRST" | "LAST" => before(&["NULLS"]),
        "CONFLICT" => before(&["ON"]),
        "DO" => after(&["NOTHING", "UPDATE"]),
        "NOTHING" => before(&["DO"]),
        "IF" => after(&["EXISTS", "NOT"]),
        "TRUE" | "FALSE" => !opens_paren,
        _ => false,
    }
}

/// True when a value can end in this piece, so what follows is not a name.
pub(super) fn ends_expression(piece: &Piece<'_>) -> bool {
    match piece.kind {
        PieceKind::Word => {
            !piece.keyword || piece.is_any_word(&["NULL", "END", "TRUE", "FALSE", "ALL"])
        }
        PieceKind::Symbol => piece.text == ")",
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reserved_words_are_sorted_for_the_binary_search() {
        assert!(super::RESERVED.is_sorted());
    }
}
