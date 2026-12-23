use std::collections::HashMap;

use dbcraft_core::domain::schema::QualifiedName;

use crate::sql_text::{normalized, replace_names};

/// Names that change between the two models. The old model is read through them, so a rename does
/// not make every key, index and view that mentions the object look different.
#[derive(Default)]
pub(crate) struct Renames {
    /// Tables and types.
    objects: HashMap<QualifiedName, QualifiedName>,
    /// By old table name.
    columns: HashMap<QualifiedName, HashMap<String, String>>,
    default_schema: String,
}

impl Renames {
    pub(crate) fn new(default_schema: &str) -> Self {
        Self {
            default_schema: default_schema.to_string(),
            ..Self::default()
        }
    }

    pub(crate) fn add_object(&mut self, from: &QualifiedName, to: &QualifiedName) {
        if from != to {
            self.objects.insert(from.clone(), to.clone());
        }
    }

    pub(crate) fn add_column(&mut self, table: &QualifiedName, from: &str, to: &str) {
        if from != to {
            let columns = self.columns.entry(table.clone()).or_default();
            columns.insert(from.to_string(), to.to_string());
        }
    }

    pub(crate) fn object(&self, name: &QualifiedName) -> QualifiedName {
        self.objects.get(name).unwrap_or(name).clone()
    }

    pub(crate) fn columns(&self, table: &QualifiedName, names: &[String]) -> Vec<String> {
        let Some(renamed) = self.columns.get(table) else {
            return names.to_vec();
        };
        let new_name = |name| renamed.get(name).unwrap_or(name).clone();
        names.iter().map(new_name).collect()
    }

    /// Comparable text, after the renames, of an expression over the columns of `table`.
    /// A name on its own is always a column there.
    pub(crate) fn expression(&self, sql: &str, table: &QualifiedName) -> String {
        let columns = self.columns.get(table);
        self.text(sql, |qualifier, name| match qualifier {
            Some(schema) => self.object_name(schema, name),
            None => columns?.get(name).cloned(),
        })
    }

    /// Comparable text, after the renames, of a type or a whole statement, where a name on its
    /// own may also be a table.
    pub(crate) fn definition(&self, sql: &str, table: Option<&QualifiedName>) -> String {
        let columns = table.and_then(|table| self.columns.get(table));
        self.text(sql, |qualifier, name| {
            let schema = qualifier.unwrap_or(&self.default_schema);
            let object = self.object_name(schema, name);
            object.or_else(|| columns?.get(name).cloned())
        })
    }

    fn object_name(&self, schema: &str, name: &str) -> Option<String> {
        let object = self.objects.get(&QualifiedName::new(schema, name))?;
        Some(object.name.clone())
    }

    fn text(&self, sql: &str, rename: impl Fn(Option<&str>, &str) -> Option<String>) -> String {
        if self.objects.is_empty() && self.columns.is_empty() {
            normalized(sql)
        } else {
            normalized(&replace_names(sql, rename))
        }
    }
}
