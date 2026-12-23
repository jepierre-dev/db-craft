use std::collections::HashSet;

use super::collector::{ready, Collector};
use super::Site;
use crate::matching::PREFIX;
use crate::query::Source;
use crate::ProposalKind;

impl Site<'_> {
    /// The tables of the `FROM` written before `end`, the last one apart.
    fn joined(&self, end: usize) -> Option<(&Source, Vec<&Source>)> {
        let sources = self.scope.levels.first()?.iter();
        let mut before: Vec<_> = sources.filter(|s| s.at < end).collect();
        let last = before.pop()?;
        Some((last, before))
    }

    /// Relations tied by a foreign key to those already in the `FROM`.
    pub(super) fn related(&self) -> HashSet<u32> {
        let sources = self.scope.levels.first().into_iter().flatten();
        let before = sources.filter(|s| s.at < self.anchor);
        let used = before.filter_map(|s| self.resolver.source_relation(s, &self.scope.ctes));
        let used: HashSet<u32> = used.collect();
        let mut related = HashSet::new();
        for link in &self.resolver.index.links {
            if used.contains(&link.from) {
                related.insert(link.to);
            }
            if used.contains(&link.to) {
                related.insert(link.from);
            }
        }
        related
    }

    /// Whole conditions for an `ON`, from the foreign keys in either direction.
    pub(super) fn join_conditions(&self, distance: u8, found: &mut Collector) {
        let Some((last, others)) = self.joined(self.anchor) else {
            return;
        };
        let relation = |source: &Source| self.resolver.source_relation(source, &self.scope.ctes);
        let Some(joined) = relation(last) else {
            return;
        };
        let links = self.resolver.index.links.iter();
        let links: Vec<_> = links
            .filter(|l| l.from == joined || l.to == joined)
            .collect();
        let mut order = 0;
        // What was written last is what usually goes on.
        for other in others.into_iter().rev() {
            let Some(relation) = relation(other) else {
                continue;
            };
            let (Some(own), Some(theirs)) =
                (self.written_qualifier(last), self.written_qualifier(other))
            else {
                continue;
            };
            if own == theirs {
                continue;
            }
            for link in &links {
                let mut directions = Vec::new();
                if (link.from, link.to) == (joined, relation) {
                    directions.push((&own, &theirs));
                }
                if (link.from, link.to) == (relation, joined) {
                    directions.push((&theirs, &own));
                }
                for (from, to) in directions {
                    let pairs = link.columns.iter().map(|(a, b)| {
                        let (a, b) = (self.write(a), self.write(b));
                        format!("{from}.{a} = {to}.{b}")
                    });
                    let sql = pairs.collect::<Vec<_>>().join(" AND ");
                    // Any of its names serves to find it.
                    let names = link
                        .columns
                        .iter()
                        .flat_map(|(a, b)| [a.as_str(), b.as_str()]);
                    let scores = names
                        .chain([sql.as_str()])
                        .filter_map(|n| found.pattern.score(n));
                    if let Some(score) = scores.min().map(|score| score.max(PREFIX)) {
                        let detail = match link.name.as_str() {
                            "" => "clave foránea".to_string(),
                            name => format!("clave foránea · {name}"),
                        };
                        let item = ready(&sql, sql.clone(), ProposalKind::JoinCondition, detail);
                        found.push_scored(score, distance, order, item);
                    }
                    order += 1;
                }
            }
        }
    }

    /// Columns that exist on both sides of a `JOIN ... USING (|)`.
    pub(super) fn shared_columns(&self, found: &mut Collector) {
        let open = self
            .frames
            .last()
            .and_then(|f| f.open)
            .unwrap_or(self.anchor);
        let Some((last, others)) = self.joined(open) else {
            return;
        };
        let columns = |s: &Source| self.resolver.columns(self.text, s, &self.scope.ctes);
        let others: Vec<_> = others.into_iter().flat_map(columns).collect();
        for (i, column) in columns(last).into_iter().enumerate() {
            if others.iter().any(|c| self.is_same(&c.name, &column.name)) {
                self.push_column(&column, "", None, (0, i as u32), found);
            }
        }
    }
}
