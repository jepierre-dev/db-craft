//! The columns of tables, views and functions.
use dbcraft_core::domain::schema::OpaqueKind;
use dbcraft_core::EngineKind;

use super::{rename, Col, Resolver};
use crate::query::Source;
use crate::text::{Span, Text};

impl Resolver<'_> {
    pub(crate) fn relation_columns(&self, relation: u32, depth: usize) -> Vec<Col> {
        if let Some(columns) = self.index.table_columns(relation) {
            let columns = columns.iter().map(|c| Col {
                name: c.name.clone(),
                native: c.column_type.native.clone(),
                generated: c.generated.is_some(),
            });
            return columns.collect();
        }
        let Some(object) = self.index.opaque(relation) else {
            return Vec::new();
        };
        let text = Text::new(
            object.definition.as_deref().unwrap_or_default(),
            self.index.engine(),
        );
        let everything = (0, text.len());
        if !matches!(object.kind, OpaqueKind::View | OpaqueKind::MaterializedView) {
            let list = text.level(everything).find_map(|i| text.group(i));
            return list.map_or(Vec::new(), |list| declared_columns(&text, list));
        }
        let Some(query) = text.level(everything).find(|&i| text.keyword(i) == "AS") else {
            return Vec::new();
        };
        let mut columns = self.output(&text, (query + 1, text.len()), &[], depth + 1);
        // `CREATE VIEW v (a, b) AS`. The options of PostgreSQL follow a `WITH`.
        let mut names = text
            .level((0, query))
            .filter(|&i| text.keyword(i.wrapping_sub(1)) != "WITH");
        if let Some(list) = names.find_map(|i| text.group(i)) {
            let names = text.split(list, ",");
            let names: Vec<_> = names.iter().filter_map(|part| text.name(part.0)).collect();
            rename(&mut columns, names.iter().map(|name| (name, "")));
        }
        columns
    }

    pub(super) fn function_columns(&self, text: &Text, name: &str, source: &Source) -> Vec<Col> {
        let known: &[&str] = match name.to_ascii_lowercase().as_str() {
            "json_each" | "json_tree" if self.index.engine() == EngineKind::Sqlite => &[
                "key", "value", "type", "atom", "id", "parent", "fullkey", "path",
            ],
            "json_each" | "jsonb_each" | "json_each_text" | "jsonb_each_text" => &["key", "value"],
            "pragma_table_info" => &["cid", "name", "type", "notnull", "dflt_value", "pk"],
            "pragma_table_xinfo" => &[
                "cid",
                "name",
                "type",
                "notnull",
                "dflt_value",
                "pk",
                "hidden",
            ],
            "pragma_index_list" => &["seq", "name", "unique", "origin", "partial"],
            "pragma_foreign_key_list" => &[
                "id",
                "seq",
                "table",
                "from",
                "to",
                "on_update",
                "on_delete",
                "match",
            ],
            _ => &[],
        };
        let column = |name: String| Col {
            name,
            ..Col::default()
        };
        if known.is_empty() {
            let name = source
                .alias
                .and_then(|i| text.name(i))
                .unwrap_or(name.to_string());
            return vec![column(name)];
        }
        known.iter().map(|name| column(name.to_string())).collect()
    }
}

/// The columns of a `CREATE TABLE`.
fn declared_columns(text: &Text, list: Span) -> Vec<Col> {
    let words = [
        "constraint",
        "primary",
        "unique",
        "foreign",
        "check",
        "exclude",
        "like",
        "collate",
        "generated",
        "default",
        "not",
        "null",
        "references",
        "storage",
        "compression",
        "options",
    ];
    let is_clause = |i: usize| words.iter().any(|word| text.is_word(i, word));
    let mut columns = Vec::new();
    for (start, end) in text.split(list, ",") {
        let Some(name) = text
            .name(start)
            .filter(|_| start < end && !is_clause(start))
        else {
            continue;
        };
        let type_end = text
            .level((start + 1, end))
            .find(|&i| is_clause(i))
            .unwrap_or(end);
        // An option of a virtual table, such as `tokenize = 'porter'`.
        if text.symbol(start + 1) == "=" {
            continue;
        }
        let rest = || text.level((start + 1, end));
        columns.push(Col {
            name,
            native: text.raw_span((start + 1, type_end)).to_string(),
            generated: rest().any(|i| text.is_word(i, "generated") && text.group(i + 3).is_some()),
        });
    }
    columns
}
