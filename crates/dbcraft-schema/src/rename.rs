use dbcraft_core::domain::schema::{
    ConstraintKind, IndexKey, ObjectId, QualifiedName, SchemaModel, Table,
};

use crate::sql_text::{default_schema, replace_names};

/// Renames a table and every reference to it, as the engine would. In objects kept as text, that
/// means every mention outside a string. Returns `false` if there is no such table.
pub fn rename_table(model: &mut SchemaModel, table: &ObjectId, new_name: &str) -> bool {
    let Some(target) = model.tables.iter_mut().find(|t| &t.id == table) else {
        return false;
    };
    let old = target.name.clone();
    let new = QualifiedName::new(old.schema.clone(), new_name);
    target.name = new.clone();

    let replace = |sql: &str| {
        replace_names(sql, |qualifier, name| {
            let same = name == old.name && qualifier.is_none_or(|q| q == old.schema);
            same.then(|| new_name.to_string())
        })
    };
    for table in &mut model.tables {
        let is_target = table.name == new;
        for constraint in &mut table.constraints {
            if let ConstraintKind::ForeignKey(fk) = &mut constraint.kind {
                if fk.referenced_table == old {
                    fk.referenced_table = new.clone();
                    constraint.native = constraint.native.as_deref().map(replace);
                }
            }
        }
        for index in table.indexes.iter_mut().filter(|_| is_target) {
            index.native = index.native.as_deref().map(replace);
        }
    }
    let default_schema = default_schema(model.engine);
    for object in &mut model.opaque {
        object.definition = object.definition.as_deref().map(|sql| {
            replace_names(sql, |qualifier, name| {
                let same = name == old.name && qualifier.unwrap_or(default_schema) == old.schema;
                same.then(|| new_name.to_string())
            })
        });
        if object.parent.as_ref() == Some(&old) {
            object.parent = Some(new.clone());
        }
    }
    true
}

/// Renames a column and every key, index, check and generated column that uses it, as well as the
/// triggers, policies and settings of its table. Views are left as they are: there is no way to
/// know which table a name comes from, and the engine will update them by itself.
pub fn rename_column(
    model: &mut SchemaModel,
    table: &ObjectId,
    column: &ObjectId,
    new_name: &str,
) -> bool {
    let Some(owner) = model.tables.iter_mut().find(|t| &t.id == table) else {
        return false;
    };
    let Some(target) = owner.columns.iter_mut().find(|c| &c.id == column) else {
        return false;
    };
    let old = std::mem::replace(&mut target.name, new_name.to_string());
    rename_inside(owner, &old, new_name);

    let table_name = owner.name.clone();
    for constraint in model.tables.iter_mut().flat_map(|t| &mut t.constraints) {
        if let ConstraintKind::ForeignKey(fk) = &mut constraint.kind {
            if fk.referenced_table == table_name && fk.referenced_columns.contains(&old) {
                rename_in(&mut fk.referenced_columns, &old, new_name);
                constraint.native = constraint
                    .native
                    .as_deref()
                    .map(|sql| replace_after_references(sql, &old, new_name));
            }
        }
    }
    let own = model.opaque.iter_mut();
    for object in own.filter(|o| o.parent.as_ref() == Some(&table_name)) {
        object.definition = object
            .definition
            .as_deref()
            .map(|sql| replace_names(sql, |_, name| (name == old).then(|| new_name.to_string())));
    }
    true
}

fn rename_inside(table: &mut Table, old: &str, new: &str) {
    let replace = |sql: &str| replace_names(sql, |_, name| (name == old).then(|| new.to_string()));
    for generated in table
        .columns
        .iter_mut()
        .filter_map(|c| c.generated.as_mut())
    {
        generated.expression = replace(&generated.expression);
    }
    for constraint in &mut table.constraints {
        let native = constraint.native.as_deref();
        constraint.native = match &mut constraint.kind {
            ConstraintKind::PrimaryKey { columns } | ConstraintKind::Unique { columns } => {
                rename_in(columns, old, new);
                native.map(replace)
            }
            ConstraintKind::ForeignKey(fk) => {
                rename_in(&mut fk.columns, old, new);
                native.map(|sql| {
                    let (own, referenced) = sql.split_at(references_at(sql));
                    replace(own) + referenced
                })
            }
            ConstraintKind::Check { expression } => {
                *expression = replace(expression);
                native.map(replace)
            }
        };
    }
    for index in &mut table.indexes {
        for part in &mut index.parts {
            match &mut part.key {
                IndexKey::Column(name) if name == old => *name = new.to_string(),
                IndexKey::Column(_) => {}
                IndexKey::Expression(sql) => *sql = replace(sql),
            }
        }
        index.predicate = index.predicate.as_deref().map(replace);
        index.native = index.native.as_deref().map(|sql| {
            // The index or the table may be called like the column: only what follows matters.
            let (head, body) = sql.split_at(sql.find('(').unwrap_or(0));
            head.to_string() + &replace(body)
        });
    }
}

fn rename_in(columns: &mut [String], old: &str, new: &str) {
    for column in columns.iter_mut().filter(|c| *c == old) {
        *column = new.to_string();
    }
}

fn replace_after_references(sql: &str, old: &str, new: &str) -> String {
    let start = references_at(sql);
    let columns = sql[start..].find('(').map_or(sql.len(), |i| start + i);
    let (head, body) = sql.split_at(columns);
    head.to_string() + &replace_names(body, |_, name| (name == old).then(|| new.to_string()))
}

/// Where the referenced side of a foreign key definition starts.
fn references_at(sql: &str) -> usize {
    dbcraft_core::services::sql_lexer::tokenize(sql)
        .iter()
        .find(|t| t.is_word(sql, "REFERENCES"))
        .map_or(sql.len(), |t| t.start)
}
