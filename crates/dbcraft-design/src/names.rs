use dbcraft_core::domain::schema::{SchemaModel, Table};
use dbcraft_core::EngineKind;

/// PostgreSQL cuts longer names without saying so.
const POSTGRES_BYTES: usize = 63;

/// `wanted`, or the first `wanted_2`, `wanted_3`... that is not taken.
pub fn free_name(wanted: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let numbered = (2..).map(|n| {
        let suffix = format!("_{n}");
        cut(wanted, POSTGRES_BYTES - suffix.len()) + &suffix
    });
    let mut names = std::iter::once(cut(wanted, POSTGRES_BYTES)).chain(numbered);
    names.find(|name| !is_taken(name)).unwrap_or_default()
}

fn cut(name: &str, bytes: usize) -> String {
    let mut end = name.len().min(bytes);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_string()
}

/// Name for a key. SQLite does not need one, and nobody wants to see one that was made up.
pub(crate) fn constraint_name(model: &SchemaModel, table: &Table, wanted: &str) -> Option<String> {
    (model.engine == EngineKind::Postgres).then(|| relation_name(model, table, wanted))
}

/// Free among the tables, views, indexes and keys of the schema, which share their names.
pub(crate) fn relation_name(model: &SchemaModel, table: &Table, wanted: &str) -> String {
    let schema = &table.name.schema;
    let fold = |name: &str| match model.engine {
        EngineKind::Sqlite => name.to_ascii_lowercase(),
        EngineKind::Postgres => name.to_string(),
    };
    let tables = model.tables.iter().filter(|t| &t.name.schema == schema);
    let mut taken: std::collections::HashSet<String> = std::collections::HashSet::new();
    for table in tables {
        taken.insert(fold(&table.name.name));
        taken.extend(table.indexes.iter().map(|i| fold(&i.name)));
        let keys = table.constraints.iter().filter_map(|c| c.name.as_ref());
        taken.extend(keys.map(|name| fold(name)));
    }
    let others = model.opaque.iter().filter(|o| &o.name.schema == schema);
    taken.extend(others.map(|o| fold(&o.name.name)));
    free_name(wanted, |name| taken.contains(&fold(name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_only_what_is_taken_and_never_splits_a_letter() {
        assert_eq!(free_name("a", |_| false), "a");
        assert_eq!(free_name("a", |n| n == "a" || n == "a_2"), "a_3");
        let long = "ñ".repeat(40);
        let name = free_name(&long, |n| !n.ends_with("_2"));
        assert!(
            name.len() <= POSTGRES_BYTES && name.ends_with("ñ_2"),
            "{name}"
        );
    }
}
