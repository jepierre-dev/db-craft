//! Each edit over a copy of the model, which is thrown away if it is refused.

mod columns;
mod enums;
mod find;
mod foreign_keys;
mod indexes;
mod keys;
mod sequences;
mod tables;

use dbcraft_core::domain::schema::{ObjectId, SchemaModel};

use crate::design::Applied;
use crate::edit::{Edit, EditError};

pub(crate) use columns::{constraint_uses, index_uses};
pub(crate) use enums::is_type;
pub(crate) use keys::{describe, describe_lost_key};

type Outcome = Result<Applied, EditError>;

impl Applied {
    fn created(id: ObjectId) -> Self {
        Self {
            created: Some(id),
            effects: Vec::new(),
        }
    }

    fn with(effects: Vec<String>) -> Self {
        Self {
            created: None,
            effects,
        }
    }
}

pub(crate) fn apply(model: &mut SchemaModel, edit: &Edit) -> Outcome {
    match edit {
        Edit::CreateTable(name) => tables::create(model, name),
        Edit::RenameTable { table, name } => tables::rename(model, table, name),
        Edit::DropTable(table) => tables::drop(model, table),

        Edit::AddColumn {
            table,
            name,
            native,
        } => columns::add(model, table, name, native),
        Edit::RenameColumn { column, name } => columns::rename(model, column, name),
        Edit::SetType { column, native } => columns::set_type(model, column, native),
        Edit::SetNullable { column, nullable } => columns::set_nullable(model, column, *nullable),
        Edit::SetDefault { column, default } => {
            columns::set_default(model, column, default.as_deref())
        }
        Edit::DropColumn(column) => columns::drop(model, column),

        Edit::SetPrimaryKey { table, columns } => keys::set_primary(model, table, columns),
        Edit::AddUnique { table, columns } => keys::add_unique(model, table, columns),
        Edit::SetUnique {
            constraint,
            columns,
        } => keys::set_unique(model, constraint, columns),
        Edit::RenameConstraint { constraint, name } => keys::rename(model, constraint, name),
        Edit::DropConstraint(constraint) => keys::drop(model, constraint),

        Edit::AddForeignKey {
            table,
            columns,
            target,
            referenced,
        } => foreign_keys::add(model, table, columns, target, referenced),
        Edit::SetForeignKey {
            constraint,
            columns,
            target,
            referenced,
            on_delete,
            on_update,
        } => {
            let ends = (columns.as_slice(), referenced.as_slice());
            foreign_keys::set(model, constraint, target, ends, (*on_delete, *on_update))
        }

        Edit::AddIndex {
            table,
            columns,
            unique,
        } => indexes::add(model, table, columns, *unique),
        Edit::SetIndex {
            index,
            columns,
            unique,
        } => indexes::set(model, index, columns, *unique),
        Edit::RenameIndex { index, name } => indexes::rename(model, index, name),
        Edit::DropIndex(index) => indexes::drop(model, index),

        Edit::CreateEnum { name, values } => enums::create(model, name, values),
        Edit::RenameEnum { enum_type, name } => enums::rename(model, enum_type, name),
        Edit::SetEnumValues { enum_type, values } => enums::set_values(model, enum_type, values),
        Edit::DropEnum(enum_type) => enums::drop(model, enum_type),
    }
}
