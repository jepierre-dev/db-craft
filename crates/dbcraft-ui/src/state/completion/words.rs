/// After these, a space is followed by a name.
const BEFORE_A_NAME: [&str; 6] = ["FROM", "JOIN", "ON", "UPDATE", "INTO", "SET"];

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(super) fn word_start(before: &str) -> usize {
    before.trim_end_matches(is_word).len()
}

pub(super) fn is_before_a_name(before: &str) -> bool {
    let before = before.trim_end();
    let word = &before[word_start(before)..];
    BEFORE_A_NAME.iter().any(|k| word.eq_ignore_ascii_case(k))
}

/// The quote just typed opens a string: the pair that comes with it is ahead, or what is behind
/// cannot be the content of one.
pub(super) fn opens_a_string(before: &str, after: &str) -> bool {
    let behind = before.strip_suffix('\'').unwrap_or(before);
    let behind = behind.chars().next_back();
    after.starts_with('\'') || behind.is_none_or(|c| !is_word(c) && c != '\'')
}
