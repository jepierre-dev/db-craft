use super::collector::{Collector, Item};
use super::objects::returns_rows;
use super::Site;
use crate::context::Place;
use crate::index::Function;

impl Site<'_> {
    /// After `something.`.
    pub(super) fn fill_qualified(&self, place: Place, found: &mut Collector) {
        let index = self.resolver.index;
        let is_expression = matches!(place, Place::Operand(_));
        let can_be_rows = matches!(place, Place::Operand(clause) if self.can_be_rows(clause));
        match place {
            Place::Operand(_) => {
                let scope = self.scope.levels.iter().flatten();
                let source = scope.clone().find(|source| {
                    let name = self.resolver.qualifier(self.text, source);
                    name.is_some_and(|name| self.is_qualifier(&name))
                });
                let columns = match source {
                    Some(source) => self.resolver.columns(self.text, source, &self.scope.ctes),
                    // Its table may not be in the `FROM` yet.
                    None => {
                        let relation = self.resolver.relation(&self.qualifiers);
                        relation.map_or(Vec::new(), |r| self.resolver.relation_columns(r, 0))
                    }
                };
                for (i, column) in columns.iter().enumerate() {
                    self.push_column(column, "", None, (0, i as u32), found);
                }
                if source.is_some() {
                    return;
                }
            }
            Place::Type => return self.types(found),
            Place::Table { .. } | Place::Procedure => {}
            _ => return,
        }
        if self.qualifiers.len() > 1 {
            return;
        }
        if place != Place::Procedure {
            let named: Vec<_> = self.whole_names().collect();
            let is_usable = |relation| {
                !is_expression || self.scope.levels.is_empty() || named.contains(&relation)
            };
            let schemas: Vec<_> = index.schemas.iter().map(|s| self.is_qualifier(s)).collect();
            for (i, relation, name) in index.relations_by_name() {
                let schema = index.relations[relation as usize].schema;
                if schemas.get(schema as usize) == Some(&true) && is_usable(relation) {
                    let distance = if index.kind(relation).1 == "partición" {
                        2
                    } else {
                        1
                    };
                    found.push(name, distance, i, || match is_expression {
                        true => Item::RelationColumns(relation),
                        false => Item::Relation(relation),
                    });
                }
            }
        }
        let is_wanted = |f: &Function| {
            self.is_qualifier(&index.schemas[f.schema as usize])
                && match place {
                    Place::Procedure => f.is_procedure,
                    _ if is_expression => !f.is_procedure && (can_be_rows || !returns_rows(f)),
                    _ => returns_rows(f),
                }
        };
        self.functions(3, is_wanted, found);
    }

    pub(super) fn is_qualifier(&self, schema: &str) -> bool {
        self.qualifiers
            .last()
            .is_some_and(|q| self.is_same(schema, q))
    }
}
