use std::ops::Range;

use dbcraft_core::ends_in_code;

use crate::state::text_edit::Edited;

fn closing_of(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '\'' | '"' => Some(c),
        _ => None,
    }
}

/// True for the characters that may need more than being inserted.
pub fn is_pair_char(c: char) -> bool {
    closing_of(c).is_some() || matches!(c, ')' | ']')
}

/// What typing `c` does when it is not just inserting it: wrap the selection, add the closing
/// half or skip over the one already there. `None` leaves it to the text box.
pub fn type_char(sql: &str, selection: Range<usize>, c: char) -> Option<Edited> {
    if !selection.is_empty() {
        let close = closing_of(c)?;
        let inner = &sql[selection.clone()];
        let mut edited = Edited::splice(sql, selection.clone(), &format!("{c}{inner}{close}"));
        let start = selection.start + c.len_utf8();
        edited.selection = start..start + inner.len();
        return Some(edited);
    }

    let at = selection.start;
    let next = sql[at..].chars().next();
    let skip = || Edited {
        sql: sql.to_string(),
        selection: at + 1..at + 1,
    };
    if matches!(c, ')' | ']') {
        return (next == Some(c)).then(skip);
    }
    let close = closing_of(c)?;
    let in_code = ends_in_code(&sql[..at]);
    let quote = c == close;
    if quote && !in_code && next == Some(c) {
        return Some(skip());
    }
    let room = next.is_none_or(|n| n.is_whitespace() || matches!(n, ')' | ']' | ',' | ';'));
    if !in_code || !room || (quote && !starts_string(&sql[..at], c)) {
        return None;
    }
    let mut edited = Edited::splice(sql, at..at, &format!("{c}{close}"));
    edited.selection = at + 1..at + 1;
    Some(edited)
}

/// Removes both halves of an empty pair.
pub fn backspace(sql: &str, selection: Range<usize>) -> Option<Edited> {
    if !selection.is_empty() {
        return None;
    }
    let at = selection.start;
    let open = sql[..at].chars().next_back()?;
    let close = closing_of(open)?;
    let empty_pair = sql[at..].starts_with(close) && ends_in_code(&sql[..at - 1]);
    empty_pair.then(|| Edited::splice(sql, at - 1..at + 1, ""))
}

/// A quote after a letter or another quote belongs to it, except for prefixes such as `E'...'`.
fn starts_string(before: &str, quote: char) -> bool {
    let word_start = before
        .rfind(|c: char| !c.is_alphanumeric() && c != '_')
        .map_or(0, |i| {
            i + before[i..].chars().next().map_or(0, char::len_utf8)
        });
    let word = &before[word_start..];
    let prefix = quote == '\'' && ["e", "x", "b", "n"].contains(&word.to_lowercase().as_str());
    prefix || (word.is_empty() && !before.ends_with(quote))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types a character where `|` is and shows the cursor in the result.
    fn typed(marked: &str, c: char) -> Option<String> {
        let at = marked.find('|').unwrap();
        type_char(&marked.replace('|', ""), at..at, c).map(show)
    }

    fn show(mut edited: Edited) -> String {
        edited.sql.insert(edited.selection.end, '|');
        edited.sql
    }

    #[test]
    fn opening_adds_the_closing_half() {
        assert_eq!(typed("count|", '(').unwrap(), "count(|)");
        assert_eq!(typed("x = | ;", '\'').unwrap(), "x = '|' ;");
        assert_eq!(typed("x = E|", '\'').unwrap(), "x = E'|'");
        assert_eq!(typed("SELECT |", '"').unwrap(), "SELECT \"|\"");
    }

    #[test]
    fn closing_skips_the_half_already_there() {
        assert_eq!(typed("f(a|)", ')').unwrap(), "f(a)|");
        assert_eq!(typed("'año|'", '\'').unwrap(), "'año'|");
        assert_eq!(typed("f(a|", ')'), None);
    }

    #[test]
    fn stays_out_of_the_way_inside_text_and_before_words() {
        for marked in ["'don|", "-- it|", "/* | */", "|name", "año|", "''|"] {
            assert_eq!(typed(marked, '\''), None, "{marked}");
        }
        assert_eq!(typed("'a|'", '('), None);
        assert_eq!(typed("|abc", '('), None);
    }

    #[test]
    fn a_selection_is_wrapped_and_stays_selected() {
        let edited = type_char("a año b", 2..6, '(').unwrap();
        assert_eq!((edited.sql.as_str(), edited.selection), ("a (año) b", 3..7));
        assert_eq!(type_char("a", 0..1, 'x'), None);
    }

    #[test]
    fn backspace_removes_an_empty_pair_only() {
        assert_eq!(backspace("f()", 2..2).map(show).unwrap(), "f|");
        assert_eq!(backspace("x ''", 3..3).map(show).unwrap(), "x |");
        assert_eq!(backspace("f(a)", 2..2), None);
        assert_eq!(backspace("'it''s'", 4..4), None);
        assert_eq!(backspace("", 0..0), None);
    }
}
