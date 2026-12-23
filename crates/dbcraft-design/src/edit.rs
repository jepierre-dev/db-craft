use dbcraft_core::domain::schema::{ObjectId, QualifiedName, ReferentialAction};
use thiserror::Error;

/// Something the user does to the design. Each one is a single step to undo.
///
/// Objects are named by identity, so an edit means the same after others have changed names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// With an automatic `id` as its primary key: a table without a key is rarely wanted.
    CreateTable(QualifiedName),
    RenameTable {
        table: ObjectId,
        name: String,
    },
    DropTable(ObjectId),

    AddColumn {
        table: ObjectId,
        name: String,
        native: String,
    },
    RenameColumn {
        column: ObjectId,
        name: String,
    },
    SetType {
        column: ObjectId,
        native: String,
    },
    SetNullable {
        column: ObjectId,
        nullable: bool,
    },
    SetDefault {
        column: ObjectId,
        default: Option<String>,
    },
    DropColumn(ObjectId),

    /// Without columns the table is left without a primary key.
    SetPrimaryKey {
        table: ObjectId,
        columns: Vec<ObjectId>,
    },
    AddUnique {
        table: ObjectId,
        columns: Vec<ObjectId>,
    },
    SetUnique {
        constraint: ObjectId,
        columns: Vec<ObjectId>,
    },
    AddForeignKey {
        table: ObjectId,
        columns: Vec<ObjectId>,
        target: ObjectId,
        referenced: Vec<ObjectId>,
    },
    SetForeignKey {
        constraint: ObjectId,
        columns: Vec<ObjectId>,
        target: ObjectId,
        referenced: Vec<ObjectId>,
        on_delete: ReferentialAction,
        on_update: ReferentialAction,
    },
    RenameConstraint {
        constraint: ObjectId,
        name: String,
    },
    DropConstraint(ObjectId),

    AddIndex {
        table: ObjectId,
        columns: Vec<ObjectId>,
        unique: bool,
    },
    SetIndex {
        index: ObjectId,
        /// Each column, and whether it goes in descending order.
        columns: Vec<(ObjectId, bool)>,
        unique: bool,
    },
    RenameIndex {
        index: ObjectId,
        name: String,
    },
    DropIndex(ObjectId),

    CreateEnum {
        name: QualifiedName,
        values: Vec<String>,
    },
    RenameEnum {
        enum_type: ObjectId,
        name: String,
    },
    SetEnumValues {
        enum_type: ObjectId,
        values: Vec<String>,
    },
    DropEnum(ObjectId),
}

impl Edit {
    /// What undoing it is called.
    pub fn label(&self) -> &'static str {
        match self {
            Self::CreateTable(_) => "crear la tabla",
            Self::RenameTable { .. } => "renombrar la tabla",
            Self::DropTable(_) => "eliminar la tabla",
            Self::AddColumn { .. } => "añadir la columna",
            Self::RenameColumn { .. } => "renombrar la columna",
            Self::SetType { .. } => "cambiar el tipo",
            Self::SetNullable { .. } => "cambiar si admite NULL",
            Self::SetDefault { .. } => "cambiar el valor por defecto",
            Self::DropColumn(_) => "eliminar la columna",
            Self::SetPrimaryKey { .. } => "cambiar la clave primaria",
            Self::AddUnique { .. } => "añadir la clave única",
            Self::SetUnique { .. } => "cambiar la clave única",
            Self::AddForeignKey { .. } => "añadir la clave foránea",
            Self::SetForeignKey { .. } => "cambiar la clave foránea",
            Self::RenameConstraint { .. } => "renombrar la restricción",
            Self::DropConstraint(_) => "eliminar la restricción",
            Self::AddIndex { .. } => "añadir el índice",
            Self::SetIndex { .. } => "cambiar el índice",
            Self::RenameIndex { .. } => "renombrar el índice",
            Self::DropIndex(_) => "eliminar el índice",
            Self::CreateEnum { .. } => "crear el tipo",
            Self::RenameEnum { .. } => "renombrar el tipo",
            Self::SetEnumValues { .. } => "cambiar los valores del tipo",
            Self::DropEnum(_) => "eliminar el tipo",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EditError {
    #[error("Ese objeto ya no está en el diseño.")]
    NotFound,
    /// It cannot be done, and why.
    #[error("{0}")]
    Refused(String),
}

impl EditError {
    pub(crate) fn refused(reason: impl Into<String>) -> Self {
        Self::Refused(reason.into())
    }
}
