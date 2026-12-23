use dbcraft_core::domain::schema::{EnumType, OpaqueKind};
use dbcraft_core::services::sql_literal::sql_literal;
use dbcraft_core::{DbValue, EngineKind};

use super::collector::{ready, Collector, Item};
use super::Site;
use crate::context::Clause;
use crate::functions::{self, Builtin};
use crate::index::Function;
use crate::ProposalKind;

impl Site<'_> {
    pub(super) fn tables(&self, is_target: bool, found: &mut Collector) {
        if !is_target {
            for (i, cte) in self.scope.ctes.iter().rev().enumerate() {
                found.push(&cte.name, 0, i as u32, || {
                    let name = self.text.raw(cte.at).to_string();
                    let detail = "consulta del WITH".to_string();
                    ready(&cte.name, name, ProposalKind::Cte, detail)
                });
            }
        }
        let related = self.related();
        let index = self.resolver.index;
        for (i, relation, name) in index.relations_by_name() {
            let Some(score) = found.pattern.score(name) else {
                continue;
            };
            let (kind, word) = index.kind(relation);
            let distance = match self.resolver.is_visible(relation) {
                _ if word == "partición" || (is_target && kind == ProposalKind::View) => 4,
                _ if related.contains(&relation) => 1,
                true => 2,
                false => 3,
            };
            found.push_scored(score, distance, i, Item::Relation(relation));
        }
        if !is_target {
            self.functions(5, returns_rows, found);
            self.builtins(5, |f| f.returns_rows, found);
        }
        self.schemas(6, |_| true, found);
    }

    /// Only those that save looking: in SQLite, the attached databases.
    pub(super) fn schemas(
        &self,
        distance: u8,
        wanted: impl Fn(u32) -> bool,
        found: &mut Collector,
    ) {
        let schemas = &self.resolver.index.schemas;
        if self.text.engine == EngineKind::Sqlite && schemas.len() < 2 {
            return;
        }
        for (i, schema) in schemas.iter().enumerate() {
            if !wanted(i as u32) {
                continue;
            }
            let insert = format!("{}.", found.write(schema));
            found.push(schema, distance, i as u32, || {
                let detail = match self.text.engine {
                    EngineKind::Postgres => "esquema",
                    EngineKind::Sqlite => "base de datos",
                };
                ready(schema, insert, ProposalKind::Schema, detail.to_string())
            });
        }
    }

    pub(super) fn functions(
        &self,
        distance: u8,
        wanted: impl Fn(&Function) -> bool,
        found: &mut Collector,
    ) {
        for (i, function) in self.resolver.index.functions.iter().enumerate() {
            if wanted(function) {
                found.push(&function.name, distance, i as u32, || {
                    Item::Function(i as u32)
                });
            }
        }
    }

    pub(super) fn builtins(
        &self,
        distance: u8,
        wanted: impl Fn(&Builtin) -> bool,
        found: &mut Collector,
    ) {
        for (i, function) in functions::builtins(self.text.engine).enumerate() {
            if wanted(&function) {
                found.push_word(function.name, distance, i as u32, || {
                    Item::Builtin(function)
                });
            }
        }
    }

    /// Whether an expression can go on after the name of that schema.
    pub(super) fn is_useful(&self, schema: u32) -> bool {
        let index = self.resolver.index;
        let mut functions = index.functions.iter();
        let mut named = self.whole_names();
        self.scope.levels.is_empty()
            || functions.any(|f| f.schema == schema && !f.is_procedure)
            || named.any(|relation| index.relations[relation as usize].schema == schema)
    }

    /// Tables of the statement without an alias, whose columns can be qualified with the schema.
    pub(super) fn whole_names(&self) -> impl Iterator<Item = u32> + '_ {
        let clause = self.clause();
        let is_allowed = self.text.engine == EngineKind::Postgres || clause != Clause::Returning;
        let sources = self.scope.levels.iter().flatten();
        let sources =
            sources.filter(move |s| is_allowed && s.alias.is_none() && s.fixed_name.is_none());
        sources.filter_map(|s| self.resolver.source_relation(s, &self.scope.ctes))
    }

    /// Aliases and tables of the statement, to go on with one of their columns.
    pub(super) fn source_names(&self, distance: u8, found: &mut Collector) {
        for (i, source) in self.scope.levels.iter().flatten().enumerate() {
            let Some(written) = self.written_qualifier(source) else {
                continue;
            };
            let name = self
                .resolver
                .qualifier(self.text, source)
                .unwrap_or_default();
            let relation = self.resolver.source_relation(source, &self.scope.ctes);
            let detail = match (source.fixed_name, relation) {
                (Some(_), _) => "fila que no se pudo insertar".to_string(),
                (_, Some(relation)) => self.resolver.index.name(relation).name.clone(),
                _ => "consulta".to_string(),
            };
            found.push(&name, distance, i as u32, || {
                ready(&name, format!("{written}."), ProposalKind::Source, detail)
            });
        }
    }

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

    pub(super) fn types(&self, found: &mut Collector) {
        let kind = ProposalKind::Type;
        for (i, name) in functions::types(self.text.engine).enumerate() {
            found.push_word(name, 0, i as u32, || {
                ready(name, name.to_string(), kind, String::new())
            });
        }
        let model = self.resolver.index.model();
        let own = model.opaque.iter().filter(|o| o.kind == OpaqueKind::Type);
        let names = model
            .enums
            .iter()
            .map(|e| &e.name)
            .chain(own.map(|o| &o.name));
        for (i, name) in names.enumerate() {
            let schemas = &self.resolver.index.schemas;
            let schema = schemas
                .iter()
                .position(|s| *s == name.schema)
                .unwrap_or_default();
            let is_visible = found.is_qualified || self.resolver.rank(schema as u32).is_some();
            let own = found.write(&name.name);
            let insert = match is_visible {
                true => own.into_owned(),
                false => format!("{}.{own}", found.write(&name.schema)),
            };
            if !found.is_qualified || self.is_qualifier(&name.schema) {
                found.push(&name.name, 1, i as u32, || {
                    ready(&name.name, insert, kind, name.schema.clone())
                });
            }
        }
    }
}

pub(super) fn returns_rows(function: &Function) -> bool {
    function.returns.starts_with("SETOF ") || function.returns.starts_with("TABLE(")
}
