use std::borrow::Cow;
use std::collections::HashMap;

use dbcraft_core::EngineKind;

use super::collector::{column_detail, ready, Collector, Item};
use super::Site;
use crate::query::branch;
use crate::resolve::Col;
use crate::ProposalKind;

impl Site<'_> {
    pub(super) fn push_column(
        &self,
        column: &Col,
        source: &str,
        qualifier: Option<&str>,
        (distance, order): (u8, u32),
        found: &mut Collector,
    ) {
        let Some(score) = found.pattern.score(&column.name) else {
            return;
        };
        let name = found.write(&column.name);
        let detail = column_detail(&column.native, source);
        let item = match qualifier {
            // Shown as it is written, or two columns with the same name would look the same.
            Some(qualifier) => {
                let insert = format!("{qualifier}.{name}");
                ready(&insert.clone(), insert, ProposalKind::Column, detail)
            }
            None => ready(
                &column.name,
                name.into_owned(),
                ProposalKind::Column,
                detail,
            ),
        };
        found.push_scored(score, distance, order, item);
    }

    /// The same for the names that stand for the same column.
    fn key<'n>(&self, name: &'n str) -> Cow<'n, str> {
        match self.text.engine {
            EngineKind::Postgres => Cow::Borrowed(name),
            EngineKind::Sqlite => Cow::Owned(name.to_ascii_lowercase()),
        }
    }

    /// The columns of every table in sight. Those whose name is repeated go with their table.
    pub(super) fn scope_columns(&self, distance: u8, found: &mut Collector) {
        let mut all = Vec::new();
        for (level, sources) in self.scope.levels.iter().enumerate() {
            for source in sources {
                let columns = self.resolver.columns(self.text, source, &self.scope.ctes);
                all.push((level, source, columns));
            }
        }
        // Nearest level with each name, and how many times it appears there.
        let mut names: HashMap<Cow<str>, (usize, usize)> = HashMap::new();
        for (level, _, columns) in &all {
            for column in columns {
                let entry = names.entry(self.key(&column.name)).or_insert((*level, 0));
                entry.1 += usize::from(entry.0 == *level);
            }
        }
        for (i, (level, source, columns)) in all.iter().enumerate() {
            let qualifier = self.written_qualifier(source);
            let distance = distance + (*level).min(3) as u8;
            for (j, column) in columns.iter().enumerate() {
                let (nearest, count) = names[&self.key(&column.name)];
                let is_ambiguous = nearest < *level || count > 1;
                let is_excluded = source.fixed_name.is_some();
                self.push_column(
                    column,
                    qualifier.as_deref().unwrap_or_default(),
                    qualifier.as_deref().filter(|_| is_ambiguous || is_excluded),
                    (distance, (i * 10_000 + j) as u32),
                    found,
                );
            }
        }
    }

    /// Columns of the table the statement writes to, which are never qualified.
    pub(super) fn target_columns(
        &self,
        only_writable: bool,
        used: &[String],
        found: &mut Collector,
    ) {
        let Some(target) = self.scope.levels.last().and_then(|sources| sources.first()) else {
            return;
        };
        let columns = self.resolver.columns(self.text, target, &[]);
        for (i, column) in columns.iter().enumerate() {
            let is_used = used.iter().any(|name| self.is_same(name, &column.name));
            if !is_used && !(only_writable && column.generated) {
                self.push_column(column, "", None, (0, i as u32), found);
            }
        }
    }

    /// Those already in the list around the cursor.
    pub(super) fn listed_columns(&self) -> Vec<String> {
        let list = self.span();
        // If it is not closed yet, only what is behind is part of it.
        let is_closed = self
            .frames
            .last()
            .and_then(|f| f.open)
            .is_some_and(|i| self.text.is_closed(i));
        let list = if is_closed { list } else { (list.0, self.hole) };
        let parts = self.text.split(list, ",");
        parts
            .iter()
            .filter_map(|part| self.text.name(part.0))
            .collect()
    }

    /// Those that already have a value in the `SET`.
    pub(super) fn assigned_columns(&self) -> Vec<String> {
        let text = self.text;
        let span = self.span();
        let is_assigned = |&i: &usize| {
            let previous = i.wrapping_sub(1);
            text.symbol(i + 1) == "="
                && (text.keyword(previous) == "SET" || text.symbol(previous) == ",")
        };
        let assigned = text.level(span).filter(is_assigned);
        assigned.filter_map(|i| text.name(i)).collect()
    }

    /// What the query returns, which can be used to sort and to group.
    pub(super) fn output_names(&self, distance: u8, found: &mut Collector) {
        let span = self.span();
        let (_, main) = crate::query::with_list(self.text, span);
        let span = branch(self.text, (main, span.1), self.anchor);
        let sources = self.scope.levels.first().into_iter().flatten();
        let known: Vec<Col> = sources
            .flat_map(|s| self.resolver.columns(self.text, s, &self.scope.ctes))
            .collect();
        let output = self.resolver.output(self.text, span, &self.scope.ctes, 0);
        for (i, column) in output.iter().enumerate() {
            if !known.iter().any(|c| self.is_same(&c.name, &column.name)) {
                self.push_column(column, "resultado", None, (distance, i as u32), found);
            }
        }
    }

    /// While there is no `FROM` yet, any column of the schema may be the one.
    pub(super) fn any_column(&self, distance: u8, found: &mut Collector) {
        for (i, name) in self.resolver.index.column_names.iter().enumerate() {
            let column = self.resolver.index.column(name).1;
            found.push(&column.name, distance, i as u32, || Item::ColumnName(*name));
        }
    }
}
