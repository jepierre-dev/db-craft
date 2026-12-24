//! The server repeats pieces of the statement in its errors, with the password among them.

use std::collections::BTreeSet;
use std::ops::Range;

use super::{embedded, redact, Secret};
use crate::services::sql_lexer::tokenize;

/// A shorter secret would also be found inside ordinary words.
const SHORT: usize = 4;
/// Without its closing quote, a password takes the rest of a script that can be very long.
const MAX_PIECES: usize = 500;
const QUOTES: [char; 9] = ['"', '\'', '`', '«', '»', '“', '”', '„', '‘'];

/// The error of a statement without the credentials that `sql`, as it was run, carried.
pub fn redact_sql_error(sql: &str, error: &str) -> String {
    let secrets = redact(sql, 0).secrets;
    let mut spans = Vec::new();
    let lower = error.to_ascii_lowercase();
    let needles: BTreeSet<String> = secrets.iter().flat_map(pieces).collect();
    for needle in &needles {
        find_all(error, &lower, needle, &mut spans);
    }
    let quoted = quoted_segments(error);
    for secret in secrets.iter().filter(|s| s.malformed) {
        // The server can cut it anywhere, as in `12a` for `12abc`.
        let whole = secret.text.to_ascii_lowercase();
        let repeated = |span: &&Range<usize>| {
            let text = error[(*span).clone()].to_ascii_lowercase();
            whole.contains(&text)
        };
        spans.extend(quoted.iter().filter(repeated).cloned());
    }
    if sql.contains("***") {
        // The statement was masked before its error, so nobody knows what to look for.
        if let (Some(first), Some(last)) = (quoted.first(), error.rfind(QUOTES)) {
            spans.push(first.start..last.max(first.end));
        }
    }

    let hidden = redact_quoted(&hide(error, spans));
    let lines: Vec<String> = hidden
        .split('\n')
        .map(|line| embedded::redact_free_text(&redact(line, 0).text))
        .collect();
    lines.join("\n")
}

/// A statement can be repeated whole, as in the context of a function.
fn redact_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for segment in quoted_segments(text) {
        out.push_str(&text[copied..segment.start]);
        out.push_str(&redact(&text[segment.clone()], 0).text);
        copied = segment.end;
    }
    out.push_str(&text[copied..]);
    out
}

/// The ways in which a secret can appear, in lowercase: the server may have changed it.
fn pieces(secret: &Secret) -> Vec<String> {
    let whole = secret.text.as_str();
    let inner = match whole.find('\'') {
        Some(open) if open <= 2 => whole[open + 1..]
            .strip_suffix('\'')
            .unwrap_or(&whole[open + 1..]),
        _ => whole,
    };
    let mut pieces = vec![whole.to_string(), inner.to_string()];
    pieces.push(inner.replace("''", "'"));
    pieces.push(inner.replace("\\'", "'").replace("\\\\", "\\"));
    if whole.starts_with('$') {
        pieces.extend(whole.split('$').nth(2).map(str::to_string));
    }
    if secret.malformed {
        pieces.extend(
            whole
                .split_whitespace()
                .take(MAX_PIECES)
                .map(str::to_string),
        );
        let bare = whole.replace(['\'', '"'], " ");
        pieces.extend(
            tokenize(&bare)
                .iter()
                .take(MAX_PIECES)
                .map(|t| t.text(&bare).to_string()),
        );
    }
    pieces.retain(|piece| !piece.is_empty());
    pieces.iter().map(|p| p.to_ascii_lowercase()).collect()
}

fn find_all(text: &str, lower: &str, needle: &str, spans: &mut Vec<Range<usize>>) {
    let short = needle.chars().count() < SHORT;
    for (start, _) in lower.match_indices(needle) {
        let end = start + needle.len();
        let alone = text[..start].ends_with(QUOTES) && text[end..].starts_with(QUOTES);
        if !short || alone {
            spans.push(start..end);
        }
    }
}

/// What the error writes between quotes, which depend on the language of the server.
fn quoted_segments(text: &str) -> Vec<Range<usize>> {
    let mut segments = Vec::new();
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find(['"', '«', '“', '„']) {
        let open = cursor + rel;
        let quote = text[open..].chars().next().unwrap_or('"');
        let start = open + quote.len_utf8();
        let closing: &[char] = match quote {
            '«' => &['»'],
            '“' | '„' => &['”', '“'],
            _ => &['"'],
        };
        let end = text[start..]
            .find(closing)
            .map_or(text.len(), |n| start + n);
        if start < end {
            segments.push(start..end);
        }
        cursor = end + text[end..].chars().next().map_or(0, char::len_utf8);
    }
    segments
}

fn hide(text: &str, mut spans: Vec<Range<usize>>) -> String {
    spans.sort_by_key(|span| span.start);
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for span in spans {
        if span.end <= copied {
            continue;
        }
        if span.start >= copied {
            out.push_str(&text[copied..span.start]);
            out.push_str("***");
        }
        copied = span.end;
    }
    out.push_str(&text[copied..]);
    out
}
