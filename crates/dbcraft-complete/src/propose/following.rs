//! What may follow something that is already complete.
use dbcraft_core::EngineKind;

use super::{keywords, Site};
use crate::context::{self, Clause, Place};
use crate::query::{is_query, with_list};
use crate::resolve::is_operand_end;

impl Site<'_> {
    /// What goes on with the `CASE` around the cursor, if there is one.
    pub(super) fn open_case(&self) -> &'static [&'static str] {
        let mut nested = 0;
        for i in (self.span().0..self.anchor).rev() {
            match (self.text.keyword(i), nested) {
                ("END", _) => nested += 1,
                ("CASE", 0) => return &["WHEN"],
                ("ELSE", 0) => return &["END"],
                ("CASE", _) => nested -= 1,
                ("WHEN", 0) => return &["THEN"],
                ("THEN", 0) => return &["WHEN", "ELSE", "END"],
                _ => {}
            }
        }
        &[]
    }

    /// Whether a word that only goes in some places goes in this one.
    pub(super) fn fits(&self, clause: Clause, word: &str) -> bool {
        let previous = self.anchor - 1;
        let symbol = self.text.symbol(previous);
        if matches!(word, "OVER" | "FILTER") {
            return symbol == ")";
        }
        if !self.open_case().is_empty() {
            return keywords::is_operator(word);
        }
        // `SELECT * |`.
        if symbol == "*" && !word.ends_with("JOIN") && !word.ends_with(" BY") {
            return word == "FROM";
        }
        let is_sqlite = self.text.engine == EngineKind::Sqlite;
        let is_delete = self.is_statement("DELETE");
        let ends = ["HAVING", "LIMIT", "OFFSET", "UNION", "INTERSECT", "EXCEPT"];
        let is_nested = self.frames.len() > 1 && !is_query(self.text, self.span().0);
        if (is_nested || is_delete) && ends.iter().any(|end| word.starts_with(end)) {
            return false;
        }
        match word {
            "OFFSET" if is_sqlite => clause == Clause::Limit,
            "ASC" | "DESC" => !matches!(self.text.keyword(previous), "ASC" | "DESC"),
            "RETURNING" if clause == Clause::Conflict => self.text.is_word(previous, "nothing"),
            _ if clause == Clause::Conflict => symbol == ")",
            "RETURNING" => ["INSERT", "UPDATE", "DELETE", "REPLACE"]
                .iter()
                .any(|verb| self.is_statement(verb)),
            // Only inside `cast(` and of an aggregate.
            "AS" if clause == Clause::Expression => {
                self.text.keyword(self.before_group()) == "CAST"
            }
            "ORDER BY" if clause == Clause::Expression => self.is_call(),
            // The list of columns is already there.
            "AS" | "DEFAULT VALUES" if clause == Clause::Insert => symbol != ")",
            "AS" if self.has_alias() => false,
            _ if clause == Clause::Join => self.fits_after_join(word),
            "USING" => is_delete && !is_sqlite,
            _ if word.ends_with("JOIN") || word.ends_with(" BY") => !is_delete,
            _ => true,
        }
    }

    /// After the table of a `JOIN`, depending on whether it already says how.
    fn fits_after_join(&self, word: &str) -> bool {
        let level: Vec<_> = self.text.level((self.span().0, self.anchor)).collect();
        let join = level.iter().rposition(|&i| self.text.keyword(i) == "JOIN");
        let join = join.unwrap_or(0);
        let kind = join
            .checked_sub(1)
            .map_or("", |i| self.text.keyword(level[i]));
        let is_whole = matches!(kind, "CROSS" | "NATURAL");
        let has_using = level[join..]
            .iter()
            .any(|&i| self.text.keyword(i) == "USING");
        match word {
            "ON" | "USING" => !is_whole && !has_using,
            "AS" => !has_using,
            // It may be the inner one of `a JOIN b JOIN c ON ... ON ...`.
            _ if word.ends_with("JOIN") => true,
            _ => is_whole || has_using || self.text.engine == EngineKind::Sqlite,
        }
    }

    fn is_statement(&self, verb: &str) -> bool {
        self.text.keyword(with_list(self.text, self.span()).1) == verb
    }

    /// `a AS b |` and `a b |`.
    fn has_alias(&self) -> bool {
        let previous = self.anchor - 1;
        let before = previous.wrapping_sub(1);
        self.text.keyword(before) == "AS"
            || self.text.name(previous).is_some()
                && self.text.symbol(before) != "."
                && is_operand_end(self.text, before)
    }

    /// After a table or an expression that has no alias yet.
    pub(super) fn may_be_new_name(&self, place: Place) -> bool {
        let Place::AfterOperand(clause) = place else {
            return false;
        };
        self.text.symbol(self.anchor - 1) != "*"
            && self.open_case().is_empty()
            && !self.has_alias()
            && matches!(
                clause,
                Clause::Select | Clause::From | Clause::Join | Clause::Update | Clause::Returning
            )
    }

    /// The clause around the cursor.
    pub(super) fn clause(&self) -> Clause {
        context::clause(self.text, self.span(), self.anchor)
    }
}
