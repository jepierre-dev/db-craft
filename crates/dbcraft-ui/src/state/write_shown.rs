//! What the user reads of a proposal: every character of it, with what is hidden or looks like
//! something else marked, and the warnings it deserves.

use std::ops::Range;

use dbcraft_core::services::sql_lexer::Token;
use dbcraft_core::{
    redact_sql_secrets, tokenize_for, visible_line, visible_sql, EngineKind, MarkCounts,
    StatementRisk, TokenKind, VisibleText, WriteKind,
};

use crate::state::write_place::place;
use crate::state::write_review::WriteProposal;
use crate::theme::sql_highlight::is_keyword;

/// Longest reason or name of a client that is shown. The server admits no longer reasons.
const MAX_LINE_CHARS: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Plain,
    Keyword,
    Number,
    Literal,
    Name,
    Sign,
    /// Also the blanks, which show no color.
    Comment,
    /// The code of a character, in place of it.
    Mark,
}

/// Text ready to be painted. The spans cover it all, in order.
#[derive(Clone, Debug, Default)]
pub struct ShownText {
    pub text: String,
    pub spans: Vec<(Range<usize>, Style)>,
    pub counts: MarkCounts,
}

impl ShownText {
    fn push(&mut self, text: &str, style: Style) {
        let start = self.text.len();
        self.text.push_str(text);
        match self.spans.last_mut() {
            Some((range, last)) if *last == style => range.end = self.text.len(),
            _ => self.spans.push((start..self.text.len(), style)),
        }
    }

    fn quoted(self) -> Self {
        let mut out = Self {
            counts: self.counts,
            ..Self::default()
        };
        out.push("«", Style::Plain);
        for (range, style) in self.spans {
            out.push(&self.text[range], style);
        }
        out.push("»", Style::Plain);
        out
    }

    /// The pieces of a part of it, without looking at the rest.
    pub fn part(&self, part: Range<usize>) -> impl Iterator<Item = (&str, Style)> {
        let first = self
            .spans
            .partition_point(|(span, _)| span.end <= part.start);
        let spans = self.spans[first..].iter();
        spans
            .take_while(move |(span, _)| span.start < part.end)
            .map(move |(span, style)| {
                let piece = span.start.max(part.start)..span.end.min(part.end);
                (&self.text[piece], *style)
            })
            .filter(|(piece, _)| !piece.is_empty())
    }

    /// `styled` receives each piece without marks, with its place in the original.
    fn of(shown: VisibleText<'_>, mut styled: impl FnMut(&mut Self, &str, Range<usize>)) -> Self {
        let mut out = Self {
            counts: shown.counts,
            ..Self::default()
        };
        for segment in shown.segments {
            match segment.mark {
                Some(_) => out.push(&segment.text, Style::Mark),
                None => styled(&mut out, &segment.text, segment.source),
            }
        }
        out
    }
}

/// Colored with the lexer that reads what will run, never with the one of the editor: if they
/// disagreed on where a comment ends, code would look like part of it.
pub fn shown_sql(sql: &str, engine: EngineKind, can_draw: impl FnMut(char) -> bool) -> ShownText {
    let tokens = tokenize_for(sql, engine);
    let mut left = tokens.iter().peekable();
    ShownText::of(visible_sql(sql, engine, can_draw), |out, _, source| {
        let mut at = source.start;
        while at < source.end {
            while left.next_if(|token| token.end <= at).is_some() {}
            let (end, style) = match left.peek() {
                Some(token) if token.start <= at => (token.end, style(token, sql)),
                Some(token) => (token.start, Style::Comment),
                None => (sql.len(), Style::Comment),
            };
            let end = end.min(source.end);
            out.push(&sql[at..end], style);
            at = end;
        }
    })
}

fn style(token: &Token, sql: &str) -> Style {
    match token.kind {
        TokenKind::StringLiteral => Style::Literal,
        TokenKind::QuotedIdent => Style::Name,
        TokenKind::Symbol => Style::Sign,
        TokenKind::Word => {
            let word = token.text(sql);
            if word.starts_with(|c: char| c.is_ascii_digit()) {
                Style::Number
            } else if is_keyword(word) {
                Style::Keyword
            } else {
                Style::Plain
            }
        }
    }
}

/// A name or a reason. Line breaks are marked too, as they could imitate the rest of the dialog.
pub fn shown_line(text: &str, can_draw: impl FnMut(char) -> bool) -> ShownText {
    let end = text.char_indices().nth(MAX_LINE_CHARS);
    let (start, rest) = text.split_at(end.map_or(text.len(), |(at, _)| at));
    let mut out = ShownText::of(visible_line(start, can_draw), |out, text, _| {
        out.push(text, Style::Plain);
    });
    if !rest.is_empty() {
        let more = format!(" [y {} caracteres más]", rest.chars().count());
        out.push(&more, Style::Comment);
    }
    out
}

/// A message of the engine: it can have several lines, and repeat what the agent wrote.
pub fn shown_message(text: &str, mut can_draw: impl FnMut(char) -> bool) -> ShownText {
    let mut out = ShownText::default();
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push("\n", Style::Plain);
        }
        for segment in visible_line(line, &mut can_draw).segments {
            let is_mark = segment.mark.is_some();
            let style = if is_mark { Style::Mark } else { Style::Plain };
            out.push(&segment.text, style);
        }
    }
    out
}

/// Everything in the dialog that somebody else wrote.
pub struct ShownProposal {
    pub connection: ShownText,
    /// Where the change would be made, each fact with its name.
    pub place: Vec<(&'static str, ShownText)>,
    pub environment: ShownText,
    /// `None` if the agent did not say.
    pub client: Option<ShownText>,
    pub reason: Option<ShownText>,
    pub sql: ShownText,
    pub sql_lines: usize,
    pub warnings: Vec<String>,
}

impl ShownProposal {
    /// `can_draw` has to ask about the font that all of this is painted with.
    pub fn new(proposal: &WriteProposal, mut can_draw: impl FnMut(char) -> bool) -> Self {
        let target = proposal.target();
        let mut line = |text: &str| shown_line(text, &mut can_draw);
        let connection = line(&target.name);
        let place = place(target).into_iter();
        let place: Vec<_> = place.map(|(name, text)| (name, line(&text))).collect();
        let environment = line(target.environment.as_deref().unwrap_or("sin marcar"));
        let client = proposal.client().map(&mut line).map(ShownText::quoted);
        let reason = proposal.reason().map(line).map(ShownText::quoted);
        let sql = shown_sql(proposal.sql(), target.engine, can_draw);

        let mut counts = MarkCounts::default();
        let others = [&client, &reason].into_iter().flatten();
        for shown in [&connection, &environment, &sql]
            .into_iter()
            .chain(others)
            .chain(place.iter().map(|(_, text)| text))
        {
            counts.hidden += shown.counts.hidden;
            counts.undrawable += shown.counts.undrawable;
            counts.foreign += shown.counts.foreign;
        }
        Self {
            connection,
            place,
            environment,
            client,
            reason,
            sql_lines: sql.text.matches('\n').count() + 1,
            sql,
            warnings: warnings(proposal, counts),
        }
    }
}

fn warnings(proposal: &WriteProposal, counts: MarkCounts) -> Vec<String> {
    let mut out = Vec::new();
    for (i, statement) in proposal.statements().iter().enumerate() {
        for risk in &statement.risks {
            let text = in_sentence(risk.description());
            out.push(format!("Sentencia {}: {text}", i + 1));
        }
    }
    for effect in &proposal.foresight().effects {
        out.push(format!(
            "Sentencia {}: {}.",
            effect.statement + 1,
            effect.description()
        ));
    }
    let marked = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("Hay 1 {one}")),
        n => Some(format!("Hay {n} {many}")),
    };
    out.extend(marked(
        counts.hidden,
        "carácter invisible, marcado en rojo.",
        "caracteres invisibles, marcados en rojo.",
    ));
    out.extend(marked(
        counts.undrawable,
        "carácter que no se puede mostrar, marcado en rojo.",
        "caracteres que no se pueden mostrar, marcados en rojo.",
    ));
    out.extend(marked(
        counts.foreign,
        "carácter que puede pasar por otro, marcado en rojo.",
        "caracteres que pueden pasar por otros, marcados en rojo.",
    ));
    if redact_sql_secrets(proposal.sql()) != **proposal.sql() {
        let text = "El SQL lleva una contraseña o una clave. El agente y su proveedor ya la \
                    conocen.";
        out.push(text.to_string());
    }
    out
}

/// Without its capital letter, unless it opens with a word of SQL.
fn in_sentence(text: &str) -> String {
    let mut chars = text.chars();
    match (chars.next(), chars.clone().next()) {
        (Some(first), Some(second)) if second.is_lowercase() => {
            first.to_lowercase().chain(chars).collect()
        }
        _ => text.to_string(),
    }
}

/// What the maximum of rows does, and what it cannot limit.
pub fn row_notes(proposal: &WriteProposal) -> Vec<String> {
    let mut out = Vec::new();
    match proposal.max_rows() {
        Some(1) => out.push("Si cambia más de 1 fila, se deshace todo.".to_string()),
        Some(max) => out.push(format!("Si cambia más de {max} filas, se deshace todo.")),
        None => {}
    }
    let mut uncounted = proposal.statements().iter();
    if uncounted.any(|s| {
        s.kind == WriteKind::Truncate
            || s.risks
                .iter()
                .any(|r| matches!(r, StatementRisk::Drop | StatementRisk::DropColumn))
    }) {
        let text = "TRUNCATE y DROP no dicen cuántas filas se pierden, y ningún máximo las limita.";
        out.push(text.to_string());
    }
    if proposal.changes_rows() {
        let text = "Las filas que cambien por triggers, por reglas o en cascada también cuentan \
                    para el máximo.";
        out.push(text.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::write_review::samples::{proposal, Sample};

    fn styles(sql: &str, engine: EngineKind) -> Vec<(String, Style)> {
        let shown = shown_sql(sql, engine, |_| true);
        let mut end = 0;
        for (range, _) in &shown.spans {
            assert_eq!(range.start, end, "nothing is left without a style");
            end = range.end;
        }
        assert_eq!(end, shown.text.len());
        let piece = |(range, style): &(Range<usize>, Style)| {
            (shown.text[range.clone()].trim().to_string(), *style)
        };
        let pieces = shown.spans.iter().map(piece);
        pieces.filter(|(text, _)| !text.is_empty()).collect()
    }

    fn comments(sql: &str, engine: EngineKind) -> Vec<String> {
        let all = styles(sql, engine).into_iter();
        all.filter(|(_, style)| *style == Style::Comment)
            .map(|(text, _)| text)
            .collect()
    }

    #[test]
    fn code_that_runs_never_looks_like_a_comment() {
        use EngineKind::{Postgres, Sqlite};
        // The editor takes each of these for a comment, or for a string, up to the end.
        let sql = "DELETE FROM a /* /* */; DROP TABLE b -- */";
        assert_eq!(comments(sql, Sqlite), ["/* /* */", "-- */"]);
        assert_eq!(comments(sql, Postgres), ["/* /* */; DROP TABLE b -- */"]);
        let sql = "DELETE FROM a -- x\r; DROP TABLE b";
        assert!(styles(sql, Postgres).contains(&("DROP".to_string(), Style::Keyword)));
        let sql = "DELETE FROM [a--b]; DROP TABLE b";
        assert_eq!(comments(sql, Sqlite), Vec::<String>::new());
        let sql = r"UPDATE a SET b = E'\'--'; DROP TABLE b";
        assert_eq!(comments(sql, Postgres), Vec::<String>::new());
        let sql = "UPDATE a SET b = $$ -- $$; DROP TABLE b";
        assert_eq!(comments(sql, Postgres), Vec::<String>::new());
    }

    #[test]
    fn a_part_has_the_same_pieces_as_the_whole() {
        let shown = shown_sql(
            "DELETE FROM ñu -- á\nWHERE a = 'é'",
            EngineKind::Sqlite,
            |_| true,
        );
        let whole: String = shown.part(0..shown.text.len()).map(|(t, _)| t).collect();
        assert_eq!(whole, shown.text);
        let from = shown.text.find("ROM").unwrap();
        let to = shown.text.find('\n').unwrap();
        let part: Vec<_> = shown.part(from..to).collect();
        let expected = [
            ("ROM", Style::Keyword),
            (" ", Style::Comment),
            ("ñu", Style::Plain),
            (" -- á", Style::Comment),
        ];
        assert_eq!(part, expected);
        assert_eq!(shown.part(to..to).count(), 0);
    }

    #[test]
    fn each_kind_of_word_has_its_style() {
        let found = styles("UPDATE t SET \"a\" = 'x' + 12", EngineKind::Postgres);
        let expected = [
            ("UPDATE", Style::Keyword),
            ("t", Style::Plain),
            ("SET", Style::Keyword),
            ("\"a\"", Style::Name),
            ("=", Style::Sign),
            ("'x'", Style::Literal),
            ("+", Style::Sign),
            ("12", Style::Number),
        ];
        let expected = expected.map(|(text, style)| (text.to_string(), style));
        assert_eq!(found, expected);
    }

    #[test]
    fn a_mark_takes_the_place_of_its_character_wherever_it_is() {
        for sql in [
            "DELETE FROM a -- b\u{202e}c",
            "DELETE FROM a WHERE b = 'x\u{202e}y'",
            "DELETE FROM a\u{202e}b",
        ] {
            let shown = shown_sql(sql, EngineKind::Postgres, |_| true);
            assert_eq!(shown.text, sql.replace('\u{202e}', "⟦U+202E⟧"));
            let marks = shown.spans.iter().filter(|(_, s)| *s == Style::Mark);
            let marks: Vec<_> = marks.map(|(r, _)| &shown.text[r.clone()]).collect();
            assert_eq!(marks, ["⟦U+202E⟧"], "{sql:?}");
        }
        // One written by hand is only text.
        let shown = shown_line("a ⟦U+202E⟧", |_| true);
        assert!(shown.spans.iter().all(|(_, style)| *style == Style::Plain));
    }

    #[test]
    fn a_reason_stays_in_its_line_and_has_an_end() {
        let shown = shown_line("a\nCaduca en 9:59", |_| true);
        assert_eq!(shown.text, "a⟦U+000A⟧Caduca en 9:59");
        let shown = shown_line(&"ñ".repeat(310), |_| true);
        assert!(shown.text.ends_with("ñ [y 10 caracteres más]"));
        assert_eq!(shown_message("a\nb\u{200b}", |_| true).text, "a\nb⟦U+200B⟧");
    }

    #[test]
    fn warnings_say_which_statement_and_count_every_mark() {
        let proposal = proposal(Sample {
            sql: "UPDATE a SET b = 1 WHERE c = 2;\nDELETE FROM p\u{430};\nDROP TABLE x CASCADE;\n\
                  ALTER TABLE y DROP COLUMN z",
            reason: Some("a\u{200b}"),
            client: Some("b\u{200b}"),
            ..Sample::default()
        });
        let shown = ShownProposal::new(&proposal, |c| c != 'Ω');
        assert_eq!(
            shown.warnings,
            [
                "Sentencia 2: este DELETE no tiene WHERE: borrará todas las filas de la tabla.",
                "Sentencia 3: DROP elimina el objeto y todo lo que contiene.",
                "Sentencia 3: CASCADE elimina también lo que depende de ello, como vistas y \
                 claves foráneas.",
                "Sentencia 4: eliminar una columna borra sus datos en todas las filas.",
                "Hay 2 caracteres invisibles, marcados en rojo.",
                "Hay 1 carácter que puede pasar por otro, marcado en rojo.",
            ]
        );
    }

    #[test]
    fn the_tables_that_would_lose_rows_are_named() {
        use dbcraft_core::{Foresight, SideEffect};
        let mut proposal = proposal(Sample {
            sql: "DROP TABLE cliente",
            max_rows: None,
            ..Sample::default()
        });
        proposal.set_foresight(Foresight {
            effects: vec![SideEffect {
                statement: 0,
                table: "cliente".to_string(),
                deletes_in: vec!["pedido".to_string()],
                detaches_in: vec!["nota".to_string()],
            }],
            refusal: None,
        });
        let shown = ShownProposal::new(&proposal, |_| true);
        let about = shown
            .warnings
            .iter()
            .find(|w| w.contains("pedido"))
            .expect("the child table is named");
        assert!(
            about.starts_with("Sentencia 1: al quitar filas de «cliente»"),
            "{about}"
        );
        assert!(about.contains("«nota» pierden esa referencia"), "{about}");
    }

    #[test]
    fn a_credential_is_shown_and_warned_about() {
        let sql = "UPDATE conf SET v = 'postgres://ana:hunter2-hunter2@db/app' WHERE id = 1";
        let proposal = proposal(Sample {
            sql,
            ..Sample::default()
        });
        let shown = ShownProposal::new(&proposal, |_| true);
        assert_eq!(shown.sql.text, sql);
        assert_eq!(shown.warnings.len(), 1);
        assert!(shown.warnings[0].contains("ya la conocen"));
    }

    #[test]
    fn an_ordinary_change_gets_no_warning_and_no_promise() {
        let shown = ShownProposal::new(&proposal(Sample::default()), |_| true);
        assert!(shown.warnings.is_empty());
    }

    #[test]
    fn what_the_maximum_does_not_limit_is_said() {
        let notes = |sql, max_rows| {
            row_notes(&proposal(Sample {
                sql,
                max_rows,
                ..Sample::default()
            }))
        };
        let update = notes("UPDATE a SET b = 1 WHERE c = 2", Some(1));
        assert_eq!(update[0], "Si cambia más de 1 fila, se deshace todo.");
        assert_eq!(update.len(), 2);
        assert_eq!(notes("CREATE TABLE a (b int)", None), Vec::<String>::new());
        for sql in ["TRUNCATE a", "DROP TABLE a", "ALTER TABLE a DROP COLUMN b"] {
            assert!(notes(sql, None)[0].starts_with("TRUNCATE y DROP"), "{sql}");
        }
    }
}
