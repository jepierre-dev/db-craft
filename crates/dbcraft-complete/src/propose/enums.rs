use dbcraft_core::domain::schema::EnumType;
use dbcraft_core::services::sql_literal::sql_literal;
use dbcraft_core::DbValue;

use super::collector::{ready, Collector, Item};
use super::Site;
use crate::context::{clause, Clause};
use crate::cursor::Literal;
use crate::resolve::Col;
use crate::{Proposal, ProposalKind};

impl Site<'_> {
    pub(super) fn enum_values(&self, values: &EnumType, found: &mut Collector) {
        for (i, value) in values.values.iter().enumerate() {
            if found.is_quoted {
                return;
            }
            let literal = sql_literal(&DbValue::Text(value.clone()), self.text.engine);
            found.push(value, 0, i as u32, || {
                ready(
                    value,
                    literal,
                    ProposalKind::EnumValue,
                    values.name.name.clone(),
                )
            });
        }
    }

    /// The same values when the opening quote is already written, and maybe the closing one.
    pub(super) fn quoted_enum_values(
        &self,
        values: &EnumType,
        literal: Literal,
        found: &mut Collector,
    ) {
        for (i, value) in values.values.iter().enumerate() {
            // It would need an `E` before the quote.
            if value.contains('\\') {
                continue;
            }
            let mut insert = value.replace('\'', "''");
            let caret = insert.len() + 1;
            if !literal.is_closed {
                insert.push('\'');
            }
            found.push(value, 0, i as u32, || {
                Item::Ready(Box::new(Proposal {
                    label: value.clone(),
                    insert,
                    caret,
                    kind: ProposalKind::EnumValue,
                    detail: values.name.name.clone(),
                }))
            });
        }
    }

    /// The enum whose values fit where the cursor is, because of what it is compared with.
    pub(super) fn expected_enum(&self) -> Option<&EnumType> {
        let column = self.compared_column()?;
        self.resolver.index.enum_type(&column.native)
    }

    fn compared_column(&self) -> Option<Col> {
        let text = self.text;
        let previous = self.anchor.checked_sub(1)?;
        let is_not_equal = |i: usize| {
            text.symbol(i) == ">" && text.symbol(i.wrapping_sub(1)) == "<"
                || text.symbol(i) == "=" && text.symbol(i.wrapping_sub(1)) == "!"
        };
        if is_not_equal(previous) {
            return self.column_before(previous - 1);
        }
        if text.symbol(previous) == "=" {
            return self.column_before(previous);
        }
        if text.keyword(previous) == "WHEN" {
            return self.case_column(previous);
        }
        let (frame, outer) = self.frames.split_last()?;
        let open = frame.open?;
        if previous != open && text.symbol(previous) != "," {
            return None;
        }
        if text.keyword(open.wrapping_sub(1)) == "IN" {
            let end = open - 1;
            let has_not = text.keyword(end.wrapping_sub(1)) == "NOT";
            return self.column_before(end - usize::from(has_not));
        }
        let outer = outer.last()?.span;
        if clause(text, outer, open) != Clause::Values {
            return None;
        }
        let position = text.split((frame.span.0, self.anchor), ",").len() - 1;
        let target = self.scope.levels.first()?.first()?;
        let columns = self.resolver.columns(text, target, &[]);
        let values = text.level(outer).find(|&i| text.keyword(i) == "VALUES")?;
        let list = text.level((target.at, values)).find_map(|i| text.group(i));
        match list {
            None => columns.into_iter().nth(position),
            Some(list) => {
                let name = text.name(text.split(list, ",").get(position)?.0)?;
                columns.into_iter().find(|c| self.is_same(&c.name, &name))
            }
        }
    }

    fn column_before(&self, end: usize) -> Option<Col> {
        self.column(&self.text.path_before(end)?.0)
    }

    /// `CASE column WHEN |`.
    fn case_column(&self, when: usize) -> Option<Col> {
        let mut nested = 0;
        for i in (0..when).rev() {
            match self.text.keyword(i) {
                "END" => nested += 1,
                "CASE" if nested > 0 => nested -= 1,
                "CASE" => {
                    let (path, next) = self.text.path(i + 1)?;
                    let is_simple = self.text.keyword(next) == "WHEN";
                    return self.column(&path).filter(|_| is_simple);
                }
                _ => {}
            }
        }
        None
    }

    /// The nearest column with that name.
    fn column(&self, path: &[String]) -> Option<Col> {
        let (name, qualifier) = path.split_last()?;
        for source in self.scope.levels.iter().flatten() {
            let own = self.resolver.qualifier(self.text, source);
            let is_other = |q: &String| !own.as_ref().is_some_and(|own| self.is_same(own, q));
            if qualifier.last().is_some_and(is_other) {
                continue;
            }
            let columns = self.resolver.columns(self.text, source, &self.scope.ctes);
            if let Some(column) = columns.into_iter().find(|c| self.is_same(&c.name, name)) {
                return Some(column);
            }
        }
        None
    }
}
