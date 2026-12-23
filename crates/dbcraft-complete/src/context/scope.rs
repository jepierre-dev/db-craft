use crate::query::{is_query, sources_at, with_list, Cte, Origin, Source};
use crate::text::{Span, Text};

/// A parenthesis around the cursor, or the whole statement.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frame {
    /// Position of the `(`. `None` for the statement.
    pub(crate) open: Option<usize>,
    pub(crate) span: Span,
}

/// The names that exist at the cursor.
#[derive(Debug, Default)]
pub(crate) struct Scope {
    /// Nearest query first.
    pub(crate) levels: Vec<Vec<Source>>,
    /// The last one with a given name is the one that counts.
    pub(crate) ctes: Vec<Cte>,
}

/// From the outside in.
pub(crate) fn frames(text: &Text, hole: usize, start: usize) -> Vec<Frame> {
    let mut frames = vec![Frame {
        open: None,
        span: (start, text.len()),
    }];
    let mut i = start;
    while i < hole {
        match text.group(i) {
            Some(span) if span.1 >= hole => {
                frames.push(Frame {
                    open: Some(i),
                    span,
                });
                i += 1;
            }
            _ => i = text.next(i),
        }
    }
    frames
}

pub(crate) fn scope(text: &Text, hole: usize, frames: &[Frame]) -> Scope {
    let mut scope = Scope::default();
    for (depth, frame) in frames.iter().enumerate() {
        let span = frame.span;
        let inner = frames[depth + 1..].iter().filter_map(|f| f.open);
        let position = inner.clone().next().unwrap_or(hole);
        if let Some(open) = frame.open {
            // The parts of an expression see what is around them. If the parenthesis is not
            // closed yet, what follows seems to be inside.
            if !is_query(text, span.0) && text.is_closed(open) {
                continue;
            }
        }
        let (ctes, main) = with_list(text, span);
        let is_in_list = position < main;
        let known = ctes.into_iter().filter(|cte| {
            let is_itself = cte.body.0 <= position && position <= cte.body.1;
            cte.at < position && (!is_itself || cte.recursive)
        });
        scope.ctes.extend(known);
        if is_in_list {
            continue;
        }
        let mut sources = sources_at(text, (main, span.1), position);
        // A subquery in a `FROM` does not see its neighbours, unless it is `LATERAL`.
        let table = inner.clone().find(|&open| {
            let mut same = sources.iter().filter(|s| s.at == open);
            same.any(|s| matches!(s.origin, Origin::Query(_)))
        });
        if let Some(open) = table {
            let is_lateral = text.keyword(open.wrapping_sub(1)) == "LATERAL";
            sources.retain(|s| is_lateral && s.at < open);
        }
        if !sources.is_empty() {
            scope.levels.insert(0, sources);
        }
    }
    scope
}
