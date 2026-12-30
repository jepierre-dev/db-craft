//! What the user reads of a proposal: every character of it, with what is hidden or looks like
//! something else marked, and the warnings it deserves.

use std::ops::Range;

use dbcraft_core::services::sql_lexer::Token;
use dbcraft_core::{
    redact_sql_secrets, tokenize_for, visible_line, visible_sql, EngineKind, MarkCounts,
    StatementRisk, TokenKind, VisibleText, WriteKind, WriteTarget,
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

/// The rehearsal before asking could not be finished.
pub const UNCHECKED: &str = "No se pudo comprobar qué otras tablas cambian.";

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

    pub fn pieces(&self) -> impl Iterator<Item = (&str, Style)> {
        self.part(0..self.text.len())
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
                // Never a panic: whoever paints compares it with the text.
                (self.text.get(piece).unwrap_or_default(), *style)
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

/// A text with names of others inside. Line breaks are marked too, as they could imitate the rest
/// of the dialog.
pub fn shown_whole_line(text: &str, can_draw: impl FnMut(char) -> bool) -> ShownText {
    ShownText::of(visible_line(text, can_draw), |out, text, _| {
        out.push(text, Style::Plain);
    })
}

/// A name or a reason, up to a length.
pub fn shown_line(text: &str, can_draw: impl FnMut(char) -> bool) -> ShownText {
    let end = text.char_indices().nth(MAX_LINE_CHARS);
    let (start, rest) = text.split_at(end.map_or(text.len(), |(at, _)| at));
    let mut out = shown_whole_line(start, can_draw);
    if !rest.is_empty() {
        let more = format!(" [y {} caracteres más]", rest.chars().count());
        out.push(&more, Style::Comment);
    }
    out
}

/// The only line breaks that the application itself puts in a message.
const PARTS_OF_A_MESSAGE: [&str; 2] = ["Detalle: ", "Sugerencia: "];

/// What the engine or the application says. It can repeat names and what the agent wrote, so any
/// other line break in it is marked.
pub fn shown_message(text: &str, mut can_draw: impl FnMut(char) -> bool) -> ShownText {
    let mut out = ShownText::default();
    let mut left = text;
    while !left.is_empty() {
        let mut breaks = left.match_indices('\n').map(|(at, _)| at);
        let end = breaks
            .find(|at| {
                let next = &left[at + 1..];
                PARTS_OF_A_MESSAGE.iter().any(|part| next.starts_with(part))
            })
            .unwrap_or(left.len());
        let line = shown_whole_line(&left[..end], &mut can_draw);
        for (piece, style) in line.pieces() {
            out.push(piece, style);
        }
        left = &left[end..];
        if let Some(next) = left.strip_prefix('\n') {
            out.push("\n", Style::Plain);
            left = next;
        }
    }
    out
}

/// Which connection it is, in one line. The words that the application adds have their own style,
/// so that no name can imitate them.
pub fn shown_connection(
    name: &str,
    group: Option<&str>,
    mut can_draw: impl FnMut(char) -> bool,
) -> ShownText {
    let mut out = shown_line(name, &mut can_draw);
    if let Some(group) = group {
        out.push(" · grupo ", Style::Comment);
        let group = shown_line(group, can_draw).quoted();
        for (piece, style) in group.pieces() {
            out.push(piece, style);
        }
    }
    out
}

/// The same inside a sentence, where there are no styles.
pub fn connection_in_words(name: &str, group: Option<&str>) -> String {
    let quoted = |text: &str| shown_line(text, |_| true).quoted().text;
    match group {
        Some(group) => format!("{}, del grupo {}", quoted(name), quoted(group)),
        None => quoted(name),
    }
}

/// Never shortened: whoever paints it cuts it, and has it whole.
pub fn shown_group(group: &str, can_draw: impl FnMut(char) -> bool) -> ShownText {
    shown_whole_line(group, can_draw).quoted()
}

/// The facts of a connection, for a question about it.
pub struct ShownConnection {
    pub name: ShownText,
    pub group: Option<ShownText>,
    /// Where it goes, each fact with its name.
    pub place: Vec<(&'static str, ShownText)>,
    pub environment: ShownText,
}

impl ShownConnection {
    /// `can_draw` has to ask about the font that all of this is painted with.
    pub fn new(
        target: &WriteTarget,
        group: Option<&str>,
        mut can_draw: impl FnMut(char) -> bool,
    ) -> Self {
        let group = group.map(|group| shown_group(group, &mut can_draw));
        let mut line = |text: &str| shown_line(text, &mut can_draw);
        let place = place(target).into_iter();
        Self {
            name: line(&target.name),
            group,
            place: place.map(|(name, text)| (name, line(&text))).collect(),
            environment: line(target.environment.as_deref().unwrap_or("sin marcar")),
        }
    }

    fn texts(&self) -> impl Iterator<Item = &ShownText> {
        let place = self.place.iter().map(|(_, text)| text);
        [&self.name, &self.environment]
            .into_iter()
            .chain(&self.group)
            .chain(place)
    }
}

/// Everything in the dialog that somebody else wrote.
pub struct ShownProposal {
    pub connection: ShownConnection,
    /// `None` if the agent did not say.
    pub client: Option<ShownText>,
    pub reason: Option<ShownText>,
    pub sql: ShownText,
    pub sql_lines: usize,
    /// Each one marked, because they can carry a table name from the database or the agent.
    pub warnings: Vec<ShownText>,
}

impl ShownProposal {
    /// `can_draw` has to ask about the font that all of this is painted with.
    pub fn new(proposal: &WriteProposal, mut can_draw: impl FnMut(char) -> bool) -> Self {
        let target = proposal.target();
        let connection = ShownConnection::new(target, proposal.group(), &mut can_draw);
        let mut line = |text: &str| shown_line(text, &mut can_draw);
        let client = proposal.client().map(&mut line).map(ShownText::quoted);
        let reason = proposal.reason().map(line).map(ShownText::quoted);
        let sql = shown_sql(proposal.sql(), target.engine, &mut can_draw);

        let mut counts = MarkCounts::default();
        let said = [&client, &reason].into_iter().flatten();
        for shown in connection.texts().chain(said).chain([&sql]) {
            add(&mut counts, shown.counts);
        }
        Self {
            connection,
            client,
            reason,
            sql_lines: sql.text.matches('\n').count() + 1,
            sql,
            warnings: warnings(proposal, counts, &mut can_draw),
        }
    }
}

fn add(counts: &mut MarkCounts, more: MarkCounts) {
    counts.hidden += more.hidden;
    counts.undrawable += more.undrawable;
    counts.foreign += more.foreign;
    counts.accents += more.accents;
}

fn warnings(
    proposal: &WriteProposal,
    mut counts: MarkCounts,
    can_draw: &mut impl FnMut(char) -> bool,
) -> Vec<ShownText> {
    let mut lines: Vec<String> = Vec::new();
    for (i, statement) in proposal.statements().iter().enumerate() {
        for risk in &statement.risks {
            let text = in_sentence(risk.description());
            lines.push(format!("Sentencia {}: {text}", i + 1));
        }
    }
    for effect in &proposal.foresight().effects {
        let text = format!(
            "Sentencia {}: {}.",
            effect.statement + 1,
            effect.description()
        );
        add(&mut counts, shown_whole_line(&text, &mut *can_draw).counts);
        lines.push(text);
    }
    if proposal.foresight().incomplete {
        lines.push(UNCHECKED.to_string());
    }
    let marked = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("Hay 1 {one}")),
        n => Some(format!("Hay {n} {many}")),
    };
    lines.extend(marked(
        counts.hidden,
        "carácter invisible, marcado en rojo.",
        "caracteres invisibles, marcados en rojo.",
    ));
    lines.extend(marked(
        counts.undrawable,
        "carácter que no se puede mostrar, marcado en rojo.",
        "caracteres que no se pueden mostrar, marcados en rojo.",
    ));
    lines.extend(marked(
        counts.foreign,
        "carácter que puede pasar por otro, marcado en rojo.",
        "caracteres que pueden pasar por otros, marcados en rojo.",
    ));
    lines.extend(marked(
        counts.accents,
        "acento separado de su letra. Se muestra como un código, en rojo.",
        "acentos separados de su letra. Se muestran como códigos, en rojo.",
    ));
    if redact_sql_secrets(proposal.sql()) != **proposal.sql() {
        let text = "El SQL lleva una contraseña o una clave. El agente y su proveedor ya la \
                    conocen.";
        lines.push(text.to_string());
    }
    lines
        .iter()
        .map(|line| shown_whole_line(line, &mut *can_draw))
        .collect()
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
        assert_eq!(
            shown_message("a\nb\u{200b}\nDetalle: c", |_| true).text,
            "a⟦U+000A⟧b⟦U+200B⟧\nDetalle: c"
        );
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
        let texts: Vec<&str> = shown.warnings.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(
            texts,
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
                ..SideEffect::default()
            }],
            refusal: None,
            incomplete: false,
        });
        let shown = ShownProposal::new(&proposal, |_| true);
        let about = shown
            .warnings
            .iter()
            .map(|w| w.text.as_str())
            .find(|w| w.contains("pedido"))
            .expect("the child table is named");
        assert!(
            about.starts_with("Sentencia 1: al quitar filas de «cliente»"),
            "{about}"
        );
        assert!(about.contains("«nota» pierden esa referencia"), "{about}");
    }

    #[test]
    fn a_rehearsal_that_could_not_finish_is_said() {
        use dbcraft_core::Foresight;
        let mut proposal = proposal(Sample {
            sql: "DELETE FROM cliente WHERE id = 1",
            ..Sample::default()
        });
        proposal.set_foresight(Foresight {
            effects: Vec::new(),
            refusal: None,
            incomplete: true,
        });
        let shown = ShownProposal::new(&proposal, |_| true);
        let texts: Vec<&str> = shown.warnings.iter().map(|w| w.text.as_str()).collect();
        assert!(
            texts.contains(&"No se pudo comprobar qué otras tablas cambian."),
            "{texts:?}"
        );
    }

    #[test]
    fn a_name_with_a_hidden_character_in_a_warning_is_marked() {
        use dbcraft_core::{Foresight, SideEffect};
        let mut proposal = proposal(Sample {
            sql: "DROP TABLE cliente",
            ..Sample::default()
        });
        proposal.set_foresight(Foresight {
            effects: vec![SideEffect {
                statement: 0,
                table: "cliente".to_string(),
                deletes_in: vec![
                    "pe\u{202e}dido\nNo se borra nada más".to_string(),
                    "x".repeat(400),
                ],
                ..SideEffect::default()
            }],
            refusal: None,
            incomplete: false,
        });
        let shown = ShownProposal::new(&proposal, |_| true);
        let about = shown
            .warnings
            .iter()
            .find(|w| w.text.contains("pe"))
            .expect("the child table is named");
        let name = "«pe⟦U+202E⟧dido⟦U+000A⟧No se borra nada más»";
        assert!(about.text.contains(name), "{}", about.text);
        // Nothing is approved without having been on screen.
        assert!(about.text.ends_with("xxx»."), "{}", about.text);
        let told = "Hay 2 caracteres invisibles, marcados en rojo.";
        assert!(shown.warnings.iter().any(|w| w.text == told));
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
        assert!(shown.warnings[0].text.contains("ya la conocen"));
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
        // Not only the ones that the statement names.
        for others in ["triggers", "reglas", "cascada", "también cuentan"] {
            assert!(update[1].contains(others), "{others}");
        }
        assert_eq!(notes("CREATE TABLE a (b int)", None), Vec::<String>::new());
        for sql in ["TRUNCATE a", "DROP TABLE a", "ALTER TABLE a DROP COLUMN b"] {
            assert!(notes(sql, None)[0].starts_with("TRUNCATE y DROP"), "{sql}");
        }
    }
}
