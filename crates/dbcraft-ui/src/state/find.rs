use std::ops::Range;

use uuid::Uuid;

use crate::state::text_edit::Edited;

/// An occurrence, in bytes to edit the text and in characters to paint it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub bytes: Range<usize>,
    pub chars: Range<usize>,
}

/// What the matches were computed for. They are only searched again when this changes.
#[derive(Clone, PartialEq, Eq)]
struct SearchKey {
    tab: Uuid,
    revision: u64,
    query: String,
    match_case: bool,
}

/// Search and replace bar of the editor.
#[derive(Default)]
pub struct FindBar {
    pub open: bool,
    pub replacing: bool,
    pub query: String,
    pub replacement: String,
    pub match_case: bool,
    /// Gives the keyboard to the search box on the next frame.
    pub focus: bool,
    matches: Vec<Match>,
    key: Option<SearchKey>,
}

impl FindBar {
    pub fn show(&mut self, replacing: bool, selected: &str) {
        self.open = true;
        self.replacing = replacing;
        self.focus = true;
        if !selected.is_empty() && !selected.contains('\n') {
            self.query = selected.to_string();
        }
    }

    pub fn refresh(&mut self, tab: Uuid, revision: u64, sql: &str) {
        let key = SearchKey {
            tab,
            revision,
            query: self.query.clone(),
            match_case: self.match_case,
        };
        if self.key.as_ref() != Some(&key) {
            self.matches = find_all(sql, &self.query, self.match_case);
            self.key = Some(key);
        }
    }

    pub fn matches(&self) -> &[Match] {
        &self.matches
    }

    /// Position of the match that is exactly the selection.
    pub fn current(&self, selection: &Range<usize>) -> Option<usize> {
        let i = self
            .matches
            .partition_point(|m| m.bytes.start < selection.start);
        self.matches
            .get(i)
            .filter(|m| m.bytes == *selection)
            .map(|_| i)
    }

    /// Next match from the selection, going round at the end of the text.
    pub fn next(&self, selection: &Range<usize>, backwards: bool) -> Option<Range<usize>> {
        let count = self.matches.len();
        let i = if backwards {
            let before = self
                .matches
                .partition_point(|m| m.bytes.start < selection.start);
            before.checked_sub(1).or(count.checked_sub(1))?
        } else {
            let from = if self.current(selection).is_some() {
                selection.end
            } else {
                selection.start
            };
            let after = self.matches.partition_point(|m| m.bytes.start < from);
            if after < count {
                after
            } else {
                0
            }
        };
        self.matches.get(i).map(|m| m.bytes.clone())
    }

    /// Replaces the selected match. `None` when the selection is not one.
    pub fn replace_current(&self, sql: &str, selection: &Range<usize>) -> Option<Edited> {
        let i = self.current(selection)?;
        let bytes = self.matches[i].bytes.clone();
        Some(Edited::splice(sql, bytes, &self.replacement))
    }

    pub fn replace_all(&self, sql: &str) -> Option<Edited> {
        let first = self.matches.first()?.bytes.start;
        let mut out = String::with_capacity(sql.len());
        let mut copied = 0;
        for m in &self.matches {
            out.push_str(&sql[copied..m.bytes.start]);
            out.push_str(&self.replacement);
            copied = m.bytes.end;
        }
        out.push_str(&sql[copied..]);
        Some(Edited {
            sql: out,
            selection: first..first,
        })
    }
}

/// Non-overlapping occurrences. Compares character by character because changing the case can
/// change the length of a text.
fn find_all(sql: &str, query: &str, match_case: bool) -> Vec<Match> {
    let wanted: Vec<char> = fold(query, match_case).collect();
    let mut found = Vec::new();
    if wanted.is_empty() {
        return found;
    }
    let mut chars = sql.char_indices().enumerate();
    while let Some((index, (start, _))) = chars.next() {
        let Some((bytes, count)) = match_at(&sql[start..], &wanted, match_case) else {
            continue;
        };
        found.push(Match {
            bytes: start..start + bytes,
            chars: index..index + count,
        });
        for _ in 1..count {
            chars.next();
        }
    }
    found
}

/// Length in bytes and characters of the match at the start of `text`.
fn match_at(text: &str, wanted: &[char], match_case: bool) -> Option<(usize, usize)> {
    let mut wanted = wanted.iter();
    let mut buffer = [0; 4];
    for (count, (at, c)) in text.char_indices().enumerate() {
        if wanted.len() == 0 {
            return Some((at, count));
        }
        for folded in fold(c.encode_utf8(&mut buffer), match_case) {
            if wanted.next() != Some(&folded) {
                return None;
            }
        }
    }
    (wanted.len() == 0).then(|| (text.len(), text.chars().count()))
}

fn fold(text: &str, match_case: bool) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(move |c| {
        let lower = (!match_case).then(|| c.to_lowercase());
        let same = match_case.then_some(c);
        same.into_iter().chain(lower.into_iter().flatten())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(sql: &str, query: &str) -> FindBar {
        let mut bar = FindBar {
            query: query.to_string(),
            replacement: "X".to_string(),
            ..FindBar::default()
        };
        bar.refresh(Uuid::nil(), 1, sql);
        bar
    }

    #[test]
    fn finds_without_case_and_with_accents() {
        let bar = bar("Año año AÑO", "año");
        let bytes: Vec<_> = bar.matches().iter().map(|m| m.bytes.clone()).collect();
        assert_eq!(bytes, [0..4, 5..9, 10..14]);
        assert_eq!(bar.matches()[2].chars, 8..11);
        assert_eq!(find_all("Año año", "año", true).len(), 1);
        assert_eq!(find_all("aaaa", "aa", true).len(), 2);
        assert!(find_all("a", "", true).is_empty());
    }

    #[test]
    fn goes_round_in_both_directions() {
        let bar = bar("a b a b a", "a");
        assert_eq!(bar.next(&(0..0), false), Some(0..1));
        assert_eq!(bar.next(&(0..1), false), Some(4..5));
        assert_eq!(bar.next(&(8..9), false), Some(0..1));
        assert_eq!(bar.next(&(0..1), true), Some(8..9));
        assert_eq!(bar.current(&(4..5)), Some(1));
        assert_eq!(bar.current(&(4..6)), None);
    }

    #[test]
    fn replaces_one_or_all() {
        let sql = "uno dos UNO";
        let bar = bar(sql, "uno");
        assert_eq!(bar.replace_all(sql).unwrap().sql, "X dos X");
        let one = bar.replace_current(sql, &(8..11)).unwrap();
        assert_eq!((one.sql.as_str(), one.selection), ("uno dos X", 9..9));
        assert_eq!(bar.replace_current(sql, &(0..2)), None);
    }

    #[test]
    fn searches_again_only_when_something_changed() {
        let mut bar = bar("a", "a");
        bar.refresh(Uuid::nil(), 1, "aaa");
        assert_eq!(bar.matches().len(), 1);
        bar.refresh(Uuid::nil(), 2, "aaa");
        assert_eq!(bar.matches().len(), 3);
    }
}
