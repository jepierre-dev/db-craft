use std::collections::{HashMap, HashSet};

use dbcraft_core::domain::schema::{
    Constraint, ConstraintKind, ForeignKey, IndexKey, ObjectId, QualifiedName, SchemaModel, Table,
};
use dbcraft_core::EngineKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The engine would reject the schema.
    Error,
    /// It can be created, but it will probably not work as expected.
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Object that has to be corrected.
    pub object: ObjectId,
    pub severity: Severity,
    pub message: String,
}

/// Finds everything that would make the schema fail, instead of stopping at the first problem.
pub fn validate(model: &SchemaModel) -> Vec<Problem> {
    let mut check = Validator {
        engine: model.engine,
        tables: HashMap::new(),
        opaque_tables: HashSet::new(),
        problems: Vec::new(),
    };
    for table in &model.tables {
        check.tables.entry(check.key(&table.name)).or_insert(table);
    }
    for object in model.opaque.iter().filter(|o| o.kind.is_table_like()) {
        let key = check.key(&object.name);
        check.opaque_tables.insert(key);
    }
    check.names(model);
    for table in &model.tables {
        check.table(table);
    }
    for enum_type in &model.enums {
        let values = enum_type.values.iter().map(|v| (v.clone(), &enum_type.id));
        for (value, id) in repeated(values) {
            let message = format!("El enum «{}» repite el valor «{value}»", enum_type.name);
            check.error(id, message);
        }
    }
    check.problems
}

struct Validator<'a> {
    engine: EngineKind,
    tables: HashMap<QualifiedName, &'a Table>,
    opaque_tables: HashSet<QualifiedName>,
    problems: Vec<Problem>,
}

impl Validator<'_> {
    fn error(&mut self, object: &ObjectId, message: String) {
        self.problems.push(Problem {
            object: object.clone(),
            severity: Severity::Error,
            message,
        });
    }

    fn warn(&mut self, object: &ObjectId, message: String) {
        self.problems.push(Problem {
            object: object.clone(),
            severity: Severity::Warning,
            message,
        });
    }

    /// SQLite considers `Users` and `users` the same name.
    fn fold(&self, name: &str) -> String {
        match self.engine {
            EngineKind::Sqlite => name.to_ascii_lowercase(),
            EngineKind::Postgres => name.to_string(),
        }
    }

    fn key(&self, name: &QualifiedName) -> QualifiedName {
        QualifiedName::new(self.fold(&name.schema), self.fold(&name.name))
    }

    /// Tables, views, sequences and indexes share a single set of names per schema.
    fn names(&mut self, model: &SchemaModel) {
        use dbcraft_core::domain::schema::OpaqueKind::*;

        let mut names = Vec::new();
        for table in &model.tables {
            names.push((self.key(&table.name), &table.id));
            for index in &table.indexes {
                let name = QualifiedName::new(table.name.schema.clone(), index.name.clone());
                names.push((self.key(&name), &index.id));
            }
        }
        for object in &model.opaque {
            let shares_names = object.kind.is_table_like()
                || matches!(object.kind, View | MaterializedView | Sequence | Index);
            if shares_names {
                names.push((self.key(&object.name), &object.id));
            }
        }
        for (name, id) in repeated(names) {
            self.error(id, format!("El nombre «{name}» está repetido"));
        }
        let enums = model.enums.iter().map(|e| (self.key(&e.name), &e.id));
        for (name, id) in repeated(enums.collect::<Vec<_>>()) {
            self.error(id, format!("El tipo «{name}» está repetido"));
        }
    }

    fn table(&mut self, table: &Table) {
        let name = &table.name;
        if name.name.trim().is_empty() {
            self.error(&table.id, "Hay una tabla sin nombre".to_string());
        }
        if table.columns.is_empty() && self.engine == EngineKind::Sqlite {
            self.error(&table.id, format!("La tabla «{name}» no tiene columnas"));
        }
        let columns = table.columns.iter().map(|c| (self.fold(&c.name), &c.id));
        for (column, id) in repeated(columns.collect::<Vec<_>>()) {
            let message = format!("La columna «{column}» está repetida en «{name}»");
            self.error(id, message);
        }
        for column in table.columns.iter().filter(|c| c.name.trim().is_empty()) {
            self.error(&column.id, format!("«{name}» tiene una columna sin nombre"));
        }
        let constraints = table.constraints.iter();
        let named = constraints.filter_map(|c| Some((self.fold(c.name.as_ref()?), &c.id)));
        for (constraint, id) in repeated(named.collect::<Vec<_>>()) {
            let message = format!("La restricción «{constraint}» está repetida en «{name}»");
            self.error(id, message);
        }
        let is_primary = |c: &&Constraint| matches!(c.kind, ConstraintKind::PrimaryKey { .. });
        for extra in table.constraints.iter().filter(is_primary).skip(1) {
            let message = format!("«{name}» tiene más de una clave primaria");
            self.error(&extra.id, message);
        }
        for constraint in &table.constraints {
            match &constraint.kind {
                ConstraintKind::PrimaryKey { columns } | ConstraintKind::Unique { columns } => {
                    self.key_columns(table, &constraint.id, columns);
                }
                ConstraintKind::ForeignKey(fk) => self.foreign_key(table, &constraint.id, fk),
                ConstraintKind::Check { .. } => {}
            }
        }
        for index in &table.indexes {
            let columns: Vec<String> = index
                .parts
                .iter()
                .filter_map(|part| match &part.key {
                    IndexKey::Column(column) => Some(column.clone()),
                    IndexKey::Expression(_) => None,
                })
                .collect();
            self.missing_columns(table, &index.id, &columns);
            if index.parts.is_empty() {
                self.error(&index.id, format!("El índice «{}» está vacío", index.name));
            }
        }
    }

    fn key_columns(&mut self, table: &Table, id: &ObjectId, columns: &[String]) {
        if columns.is_empty() {
            let message = format!("«{}» tiene una clave sin columnas", table.name);
            self.error(id, message);
        }
        self.missing_columns(table, id, columns);
    }

    fn missing_columns(&mut self, table: &Table, id: &ObjectId, columns: &[String]) {
        for column in columns {
            let name = self.fold(column);
            // `rowid` always exists in SQLite, even though it is never declared.
            let implicit = self.engine == EngineKind::Sqlite && name == "rowid";
            if !implicit && !table.columns.iter().any(|c| self.fold(&c.name) == name) {
                let message = format!("La columna «{column}» no existe en «{}»", table.name);
                self.error(id, message);
            }
        }
    }

    fn foreign_key(&mut self, table: &Table, id: &ObjectId, fk: &ForeignKey) {
        self.key_columns(table, id, &fk.columns);
        let target_key = self.key(&fk.referenced_table);
        let Some(&target) = self.tables.get(&target_key) else {
            if !self.opaque_tables.contains(&target_key) {
                let message = format!(
                    "La clave foránea de «{}» apunta a la tabla «{}», que no existe",
                    table.name, fk.referenced_table
                );
                self.error(id, message);
            }
            return;
        };
        let referenced = if fk.referenced_columns.is_empty() {
            target.primary_key().unwrap_or_default()
        } else {
            &fk.referenced_columns
        };
        self.missing_columns(target, id, referenced);
        if fk.columns.len() != referenced.len() {
            let message = format!(
                "La clave foránea de «{}» usa {} columnas, pero apunta a {} de «{}»",
                table.name,
                fk.columns.len(),
                referenced.len(),
                target.name
            );
            self.error(id, message);
        } else if !is_unique(target, referenced) {
            let message = format!(
                "La clave foránea de «{}» apunta a columnas de «{}» que no son únicas",
                table.name, target.name
            );
            // SQLite accepts it and then fails on every write.
            match self.engine {
                EngineKind::Postgres => self.error(id, message),
                EngineKind::Sqlite => self.warn(id, message),
            }
        }
    }
}

fn is_unique(table: &Table, columns: &[String]) -> bool {
    let sorted = |names: &mut dyn Iterator<Item = &String>| {
        let mut names: Vec<String> = names.map(|n| n.to_ascii_lowercase()).collect();
        names.sort();
        names
    };
    let wanted = sorted(&mut columns.iter());
    let by_constraint = table.constraints.iter().any(|c| match &c.kind {
        ConstraintKind::PrimaryKey { columns } | ConstraintKind::Unique { columns } => {
            sorted(&mut columns.iter()) == wanted
        }
        _ => false,
    });
    by_constraint
        || table.indexes.iter().any(|index| {
            let mut names = index.parts.iter().filter_map(|p| match &p.key {
                IndexKey::Column(name) => Some(name),
                IndexKey::Expression(_) => None,
            });
            index.unique
                && index.predicate.is_none()
                && index.parts.len() == wanted.len()
                && sorted(&mut names) == wanted
        })
}

fn repeated<'a, K: std::hash::Hash + Eq + Clone>(
    names: impl IntoIterator<Item = (K, &'a ObjectId)>,
) -> Vec<(K, &'a ObjectId)> {
    let mut seen = HashSet::new();
    names
        .into_iter()
        .filter(|(name, _)| !seen.insert(name.clone()))
        .collect()
}
