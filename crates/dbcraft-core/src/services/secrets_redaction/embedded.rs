//! Credentials inside a SQL literal: connection strings, URLs and code between `$$`.

use std::ops::Range;

use super::{redact, Secret, MAX_DEPTH};
use crate::services::connection_url::{percent_decode, url_password_spans};
use crate::services::sql_lexer::tokenize;

const KEY: &str = "password";

/// The literal without its credentials, and which ones they were. `None` if it has none.
pub(super) fn redact_literal(literal: &str, depth: usize) -> Option<(String, Vec<Secret>)> {
    let bytes = literal.as_bytes();
    let may_have = literal.contains("://")
        || bytes
            .windows(KEY.len())
            .any(|w| w.eq_ignore_ascii_case(KEY.as_bytes()));
    if !may_have {
        return None;
    }

    let (open, close) = delimiters(literal);
    let inner = &literal[open..literal.len() - close];
    let mut secrets = Vec::new();
    let text = if literal.starts_with('$') {
        let code = match depth < MAX_DEPTH {
            true => redact(inner, depth + 1),
            false => Default::default(),
        };
        let inner = if depth < MAX_DEPTH { &code.text } else { inner };
        secrets.extend(code.secrets);
        // In code, `password = x` is a comparison between columns.
        let first: Vec<_> = tokenize(inner).into_iter().take(2).collect();
        let conninfo = first.get(1).is_some_and(|t| t.is_symbol(inner, "="));
        mask(
            inner,
            &credential_spans(inner, true, conninfo),
            &mut secrets,
        )
    } else {
        let (plain, places) = decode(inner, literal.starts_with(['E', 'e']));
        let mut spans = credential_spans(&plain, false, true);
        for span in &mut spans {
            // What the server repeats can be the text as written or its value.
            secrets.extend(both_forms(&plain[span.clone()]));
            *span = places[span.start]..places[span.end];
        }
        mask(inner, &spans, &mut secrets)
    };
    if secrets.is_empty() {
        return None;
    }
    let end = literal.len() - close;
    Some((
        format!("{}{text}{}", &literal[..open], &literal[end..]),
        secrets,
    ))
}

/// Hides what looks like a credential in text that is not SQL.
pub(super) fn redact_free_text(text: &str) -> String {
    mask(text, &credential_spans(text, true, true), &mut Vec::new())
}

fn mask(text: &str, spans: &[Range<usize>], secrets: &mut Vec<Secret>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for span in spans {
        out.push_str(&text[copied..span.start]);
        out.push_str("***");
        secrets.extend(both_forms(&text[span.clone()]));
        copied = span.end;
    }
    out.push_str(&text[copied..]);
    out
}

/// As written, and decoded in case it comes from a URL.
fn both_forms(text: &str) -> [Secret; 2] {
    [text.to_string(), percent_decode(text)].map(|text| Secret {
        text,
        malformed: false,
    })
}

/// Lengths of what opens and closes the literal. It may be left open.
fn delimiters(literal: &str) -> (usize, usize) {
    let open = match literal.strip_prefix('$') {
        Some(rest) => rest.find('$').map_or(1, |n| n + 2),
        None => literal.find('\'').map_or(0, |n| n + 1),
    };
    let delimiter = match literal.starts_with('$') {
        true => &literal[..open],
        false => "'",
    };
    let closed = literal.len() >= open + delimiter.len() && literal.ends_with(delimiter);
    (open, if closed { delimiter.len() } else { 0 })
}

/// The value of a quoted literal, and where each of its bytes is in `inner`.
fn decode(inner: &str, backslashes: bool) -> (String, Vec<usize>) {
    let mut plain = String::with_capacity(inner.len());
    let mut places = Vec::with_capacity(inner.len() + 1);
    let mut chars = inner.char_indices().peekable();
    while let Some((at, mut c)) = chars.next() {
        let escaped = match c {
            '\'' => chars.next_if(|(_, next)| *next == '\''),
            '\\' if backslashes => chars.next(),
            _ => None,
        };
        if let Some((_, next)) = escaped {
            c = next;
        }
        plain.push(c);
        places.resize(plain.len(), at);
    }
    places.push(inner.len());
    (plain, places)
}

/// Passwords of URLs and of `key=value` strings, in order and without overlaps.
fn credential_spans(text: &str, quotes_end: bool, spaces: bool) -> Vec<Range<usize>> {
    let mut found = url_password_spans(text, quotes_end);
    found.extend(conninfo_spans(text, quotes_end, spaces));
    found.sort_by_key(|span| span.start);
    let mut spans: Vec<Range<usize>> = Vec::with_capacity(found.len());
    for span in found {
        match spans.last_mut() {
            Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
            _ => spans.push(span),
        }
    }
    spans.retain(|span| text[span.clone()].trim_matches('\'') != "***");
    spans
}

/// `spaces` accepts them around the `=`, as PostgreSQL does.
fn conninfo_spans(text: &str, quotes_end: bool, spaces: bool) -> Vec<Range<usize>> {
    let lower = text.to_ascii_lowercase();
    let skip = |at: usize| match spaces {
        true => text.len() - text[at..].trim_start().len(),
        false => at,
    };
    let mut spans = Vec::new();
    let mut cursor = 0;
    while let Some(rel) = lower[cursor..].find(KEY) {
        let key = cursor + rel;
        cursor = key + KEY.len();
        let equals = skip(cursor);
        if !text[equals..].starts_with('=') {
            continue;
        }
        let start = skip(equals + 1);
        let word = text[..key].rfind(char::is_whitespace).map_or(0, |n| n + 1);
        let in_url = text[word..key].contains("://");
        let end = start + value_length(&text[start..], in_url, quotes_end);
        if start < end {
            spans.push(start..end);
        }
        cursor = end;
    }
    spans
}

fn value_length(text: &str, in_url: bool, quotes_end: bool) -> usize {
    let quoted = text.starts_with('\'');
    let mut chars = text.char_indices().skip(usize::from(quoted));
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '\'' if quoted => return at + 1,
            _ if quoted => {}
            '&' if in_url => return at,
            '\'' | '"' if quotes_end => return at,
            c if c.is_whitespace() => return at,
            _ => {}
        }
    }
    text.len()
}
