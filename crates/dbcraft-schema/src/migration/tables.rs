use dbcraft_core::domain::schema::{
    Column, Constraint, ConstraintKind, Index, ObjectId, QualifiedName, SchemaModel, Table,
};
use dbcraft_core::EngineKind;

use super::{Context, MigrationStep, Phase, Statements};
use crate::ddl::{
    add_constraint, column_definition, create_index, create_table, default_value, is_added_later,
};
use crate::diff::{Action, ColumnAspect};
use crate::sql_text::{quote, quote_qualified, string_literal};

pub(super) fn statements(context: &Context<'_>, object: &ObjectId, action: &Action) -> Statements {
    let to = context.to;
    let engine = to.engine;
    let one = |phase, sql: String| Some(vec![(phase, sql)]);
    match action {
        Action::CreateTable(name) => Some(new_table(to.table(name)?, engine)),
        Action::DropTable(name) => one(Phase::DropTable, drop_table(name)),
        Action::RenameTable { from, to, .. } => rename_table(from, to, engine),
        Action::CommentTable(name) => {
            let comment = to.table(name)?.comment.as_deref();
            one(
                Phase::Comment,
                comment_on("TABLE", &quote_qualified(name), comment),
            )
        }
        Action::AddColumn { table, column } => {
            let column = to.table(table)?.column(column)?;
            if engine == EngineKind::Sqlite && !sqlite_can_add(column) {
                return None;
            }
            let definition = column_definition(column, engine);
            let mut all = vec![(
                Phase::Column,
                alter(table, &format!("ADD COLUMN {definition}")),
            )];
            all.extend(column_comment(table, column, engine));
            Some(all)
        }
        Action::DropColumn { table, column } => {
            let sql = alter(table, &format!("DROP COLUMN {}", quote(column)));
            one(Phase::DropColumn, sql)
        }
        Action::RenameColumn {
            table, from, to, ..
        } => {
            let sql = format!("RENAME COLUMN {} TO {}", quote(from), quote(to));
            one(Phase::Rename, alter(table, &sql))
        }
        Action::AlterColumn {
            table,
            column,
            aspect,
        } if context.is_postgres() => {
            let column = to.table(table)?.column(column)?;
            alter_column(table, column, aspect).map(|step| vec![step])
        }
        Action::AddConstraint { table, .. } if context.is_postgres() => {
            let table = to.table(table)?;
            Some(vec![new_constraint(table, constraint(to, object)?)])
        }
        Action::DropConstraint { table, .. } if context.is_postgres() => {
            let name = constraint(context.from, object)?.name.as_deref()?;
            one(Phase::Detach, drop_constraint(table, name))
        }
        Action::AlterConstraint { table, .. } if context.is_postgres() => {
            let new = constraint(to, object)?;
            let name = new.name.as_deref()?;
            Some(vec![
                (Phase::Detach, drop_constraint(table, name)),
                new_constraint(to.table(table)?, new),
            ])
        }
        Action::RenameConstraint { table, from, to } if context.is_postgres() => {
            let sql = format!("RENAME CONSTRAINT {} TO {}", quote(from), quote(to));
            one(Phase::Rename, alter(table, &sql))
        }
        Action::CreateIndex { table, .. } => {
            let table = to.table(table)?;
            let sql = create_index(table, index(table, object)?, engine);
            one(Phase::Constraint, sql)
        }
        Action::DropIndex { table, index } => one(Phase::Detach, drop_index(table, index)),
        Action::AlterIndex { table, index: name } => {
            let new = to.table(table)?;
            let sql = create_index(new, index(new, object)?, engine);
            Some(vec![
                (Phase::Detach, drop_index(table, name)),
                (Phase::Constraint, sql),
            ])
        }
        Action::RenameIndex { table, from, to } if context.is_postgres() => {
            let old = QualifiedName::new(&table.schema, from);
            let sql = format!(
                "ALTER INDEX {} RENAME TO {}",
                quote_qualified(&old),
                quote(to)
            );
            one(Phase::Rename, sql)
        }
        // SQLite cannot rename an index.
        Action::RenameIndex { table, from, .. } => {
            let new = to.table(table)?;
            let sql = create_index(new, index(new, object)?, engine);
            Some(vec![
                (Phase::Detach, drop_index(table, from)),
                (Phase::Constraint, sql),
            ])
        }
        _ => None,
    }
}

/// A table another one refers to has to be dropped after it. Cycles are left as they are.
pub(super) fn drop_children_first(context: &Context<'_>, steps: &mut [MigrationStep]) {
    let tables = &context.from.tables;
    let parents = |sql: &str| {
        let table = tables.iter().find(|t| drop_table(&t.name) == sql);
        let names = table.into_iter().flat_map(Table::foreign_keys);
        names
            .map(|(_, fk)| drop_table(&fk.referenced_table))
            .filter(|parent| parent != sql)
            .collect::<Vec<_>>()
    };
    for _ in 0..steps.len() {
        let mut moved = false;
        for child in 0..steps.len() {
            for parent in parents(&steps[child].sql) {
                if let Some(earlier) = steps[..child].iter().position(|s| s.sql == parent) {
                    steps[earlier..=child].rotate_left(1);
                    moved = true;
                    break;
                }
            }
        }
        if !moved {
            break;
        }
    }
}

fn new_table(table: &Table, engine: EngineKind) -> Vec<(Phase, String)> {
    let mut all = vec![(Phase::CreateTable, create_table(table, engine))];
    let later = table
        .constraints
        .iter()
        .filter(|c| is_added_later(c, engine));
    all.extend(later.map(|c| new_constraint(table, c)));
    let indexes = table.indexes.iter();
    all.extend(indexes.map(|i| (Phase::Constraint, create_index(table, i, engine))));
    if engine == EngineKind::Postgres {
        if let Some(comment) = &table.comment {
            let name = quote_qualified(&table.name);
            all.push((Phase::Comment, comment_on("TABLE", &name, Some(comment))));
        }
    }
    let columns = table.columns.iter();
    all.extend(columns.filter_map(|c| column_comment(&table.name, c, engine)));
    all
}

fn column_comment(
    table: &QualifiedName,
    column: &Column,
    engine: EngineKind,
) -> Option<(Phase, String)> {
    let comment = column.comment.as_deref()?;
    let target = format!("{}.{}", quote_qualified(table), quote(&column.name));
    (engine == EngineKind::Postgres)
        .then(|| (Phase::Comment, comment_on("COLUMN", &target, Some(comment))))
}

fn new_constraint(table: &Table, item: &Constraint) -> (Phase, String) {
    let phase = match item.kind {
        ConstraintKind::ForeignKey(_) => Phase::ForeignKey,
        _ => Phase::Constraint,
    };
    (phase, add_constraint(table, item))
}

fn alter_column(
    table: &QualifiedName,
    column: &Column,
    aspect: &ColumnAspect,
) -> Option<(Phase, String)> {
    let name = quote(&column.name);
    let change = match aspect {
        ColumnAspect::Type { to, .. } => {
            let collation = column.collation.as_ref();
            let collation = collation
                .map(|c| format!(" COLLATE {c}"))
                .unwrap_or_default();
            format!("TYPE {to}{collation} USING {name}::{to}")
        }
        ColumnAspect::Nullable(true) => "DROP NOT NULL".to_string(),
        ColumnAspect::Nullable(false) => "SET NOT NULL".to_string(),
        ColumnAspect::Default {
            to: Some(value), ..
        } => {
            format!("SET DEFAULT {}", default_value(value, EngineKind::Postgres))
        }
        ColumnAspect::Default { to: None, .. } => "DROP DEFAULT".to_string(),
        ColumnAspect::Comment => {
            let target = format!("{}.{name}", quote_qualified(table));
            let sql = comment_on("COLUMN", &target, column.comment.as_deref());
            return Some((Phase::Comment, sql));
        }
        ColumnAspect::Identity
        | ColumnAspect::Generated
        | ColumnAspect::Collation
        | ColumnAspect::Extra => return None,
    };
    let sql = alter(table, &format!("ALTER COLUMN {name} {change}"));
    Some((Phase::Column, sql))
}

/// What `ALTER TABLE ... ADD COLUMN` accepts in SQLite when there are rows already.
fn sqlite_can_add(column: &Column) -> bool {
    let default = column.default.as_deref().unwrap_or("NULL");
    let has_value = !default.eq_ignore_ascii_case("NULL");
    let is_constant =
        !default.starts_with('(') && !default.to_ascii_uppercase().contains("CURRENT_");
    column.identity.is_none()
        && column.generated.as_ref().is_none_or(|g| !g.stored)
        && is_constant
        && (column.nullable || has_value)
}

fn rename_table(from: &QualifiedName, to: &QualifiedName, engine: EngineKind) -> Statements {
    let mut all = Vec::new();
    let mut current = from.clone();
    if from.schema != to.schema {
        if engine == EngineKind::Sqlite {
            return None;
        }
        let sql = alter(&current, &format!("SET SCHEMA {}", quote(&to.schema)));
        all.push((Phase::Rename, sql));
        current.schema = to.schema.clone();
    }
    if from.name != to.name {
        let sql = alter(&current, &format!("RENAME TO {}", quote(&to.name)));
        all.push((Phase::Rename, sql));
    }
    Some(all)
}

fn constraint<'a>(model: &'a SchemaModel, id: &ObjectId) -> Option<&'a Constraint> {
    let mut all = model.tables.iter().flat_map(|t| &t.constraints);
    all.find(|c| &c.id == id)
}

fn index<'a>(table: &'a Table, id: &ObjectId) -> Option<&'a Index> {
    table.indexes.iter().find(|i| &i.id == id)
}

fn alter(table: &QualifiedName, change: &str) -> String {
    format!("ALTER TABLE {} {change}", quote_qualified(table))
}

fn drop_table(name: &QualifiedName) -> String {
    format!("DROP TABLE {}", quote_qualified(name))
}

fn drop_constraint(table: &QualifiedName, name: &str) -> String {
    alter(table, &format!("DROP CONSTRAINT {}", quote(name)))
}

fn drop_index(table: &QualifiedName, index: &str) -> String {
    let name = QualifiedName::new(&table.schema, index);
    format!("DROP INDEX {}", quote_qualified(&name))
}

pub(super) fn comment_on(kind: &str, target: &str, comment: Option<&str>) -> String {
    let text = match comment {
        Some(text) => string_literal(text, EngineKind::Postgres),
        None => "NULL".to_string(),
    };
    format!("COMMENT ON {kind} {target} IS {text}")
}
