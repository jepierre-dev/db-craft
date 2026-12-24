//! How well what is written matches a name.

/// Lower is better. Kinds of match go first: exact, prefix, initials and approximate. The
/// second number tells approximate matches apart.
pub(crate) type Score = (u8, u8);

pub(crate) const PREFIX: Score = (1, 0);

pub(crate) struct Pattern {
    /// In lowercase.
    text: String,
    is_ascii: bool,
}

impl Pattern {
    pub(crate) fn new(written: &str) -> Self {
        let text = written.to_lowercase();
        Self {
            is_ascii: text.is_ascii(),
            text,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub(crate) fn score(&self, name: &str) -> Option<Score> {
        if self.text.is_empty() {
            return Some(PREFIX);
        }
        if name.is_ascii() && self.is_ascii {
            // Every kind of match has these letters in this order, and most names do not.
            let mut letters = name.bytes().map(|b| b.to_ascii_lowercase());
            if !self.text.bytes().all(|p| letters.any(|b| b == p)) {
                return None;
            }
            return score(self.text.as_bytes(), name.as_bytes(), |b| {
                (
                    b.to_ascii_lowercase(),
                    b.is_ascii_uppercase(),
                    b.is_ascii_alphanumeric(),
                )
            });
        }
        let name: Vec<char> = name.chars().collect();
        let pattern: Vec<char> = self.text.chars().collect();
        score(&pattern, &name, |c| {
            let lower = c.to_lowercase().next().unwrap_or(c);
            (lower, c.is_uppercase(), c.is_alphanumeric())
        })
    }
}

/// `read` gives the lowercase of a character, whether it was uppercase, and whether it is part
/// of a word.
fn score<T: Copy + PartialEq>(
    pattern: &[T],
    name: &[T],
    read: impl Fn(T) -> (T, bool, bool),
) -> Option<Score> {
    if pattern.len() > name.len() {
        return None;
    }
    let lower = |i: usize| read(name[i]).0;
    let matches_at = |start: usize| {
        name.len() - start >= pattern.len()
            && pattern
                .iter()
                .enumerate()
                .all(|(i, &p)| lower(start + i) == p)
    };
    if matches_at(0) {
        return Some(if pattern.len() == name.len() {
            (0, 0)
        } else {
            PREFIX
        });
    }
    let starts_word = |i: usize| {
        let (_, is_upper, is_word) = read(name[i]);
        is_word
            && (i == 0 || {
                let (_, was_upper, was_word) = read(name[i - 1]);
                !was_word || (is_upper && !was_upper)
            })
    };
    let starts = || (0..name.len()).filter(|&i| starts_word(i));
    let mut initials = starts().map(lower);
    if pattern.len() >= 2 && pattern.iter().all(|&p| initials.next() == Some(p)) {
        return Some((2, 0));
    }
    if starts().any(matches_at) {
        return Some((3, 0));
    }
    if pattern.len() >= 2 && (0..name.len()).any(matches_at) {
        return Some((3, 1));
    }
    // Letters in the same order, starting with that of some word.
    let first = starts().find(|&i| lower(i) == pattern[0])?;
    let mut rest = (first..name.len()).map(lower);
    let is_there = pattern.len() >= 3 && pattern.iter().all(|&p| rest.any(|c| c == p));
    is_there.then_some((3, 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn better_matches_come_first() {
        for (pattern, name, expected) in [
            ("Orders", "orders", Some((0, 0))),
            ("ord", "orders", Some((1, 0))),
            ("", "orders", Some((1, 0))),
            ("oi", "order_items", Some((2, 0))),
            ("oi", "OrderItems", Some((2, 0))),
            ("item", "order_items", Some((3, 0))),
            ("tem", "order_items", Some((3, 1))),
            ("orit", "order_items", Some((3, 2))),
            ("cust", "accounts", None),
            ("o", "accounts", None),
            ("ordersx", "orders", None),
            ("AÑ", "año_fiscal", Some((1, 0))),
            ("af", "año_fiscal", Some((2, 0))),
        ] {
            assert_eq!(
                Pattern::new(pattern).score(name),
                expected,
                "{pattern} {name}"
            );
        }
    }
}
