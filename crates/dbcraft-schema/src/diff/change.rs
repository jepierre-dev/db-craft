use std::fmt;

use dbcraft_core::domain::schema::{ObjectId, OpaqueKind, QualifiedName};

/// What applying a change could do to existing data and queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Risk {
    Safe,
    /// It may fail with the existing rows or break queries, but it does not lose data.
    Caution,
    /// It loses data that cannot be recovered.
    Destructive,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Self::Safe => "Seguro",
            Self::Caution => "Cuidado",
            Self::Destructive => "Destructivo",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The object in the target model or, if it disappears, in the original one.
    pub object: ObjectId,
    pub action: Action,
    pub risk: Risk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    CreateTable(QualifiedName),
    DropTable(QualifiedName),
    RenameTable {
        from: QualifiedName,
        to: QualifiedName,
        /// Deduced from the structure because nothing else proves it is the same table.
        inferred: bool,
    },
    AlterTableOptions(QualifiedName),
    CommentTable(QualifiedName),
    AddColumn {
        table: QualifiedName,
        column: String,
    },
    DropColumn {
        table: QualifiedName,
        column: String,
    },
    RenameColumn {
        table: QualifiedName,
        from: String,
        to: String,
        /// Deduced from the structure because nothing else proves it is the same column.
        inferred: bool,
    },
    AlterColumn {
        table: QualifiedName,
        column: String,
        aspect: ColumnAspect,
    },
    /// Constraints without a name are described by their definition.
    AddConstraint {
        table: QualifiedName,
        constraint: String,
    },
    DropConstraint {
        table: QualifiedName,
        constraint: String,
    },
    AlterConstraint {
        table: QualifiedName,
        constraint: String,
    },
    RenameConstraint {
        table: QualifiedName,
        from: String,
        to: String,
    },
    CreateIndex {
        table: QualifiedName,
        index: String,
    },
    DropIndex {
        table: QualifiedName,
        index: String,
    },
    AlterIndex {
        table: QualifiedName,
        index: String,
    },
    RenameIndex {
        table: QualifiedName,
        from: String,
        to: String,
    },
    CreateEnum(QualifiedName),
    DropEnum(QualifiedName),
    RenameEnum {
        from: QualifiedName,
        to: QualifiedName,
    },
    AddEnumValue {
        name: QualifiedName,
        value: String,
    },
    DropEnumValue {
        name: QualifiedName,
        value: String,
    },
    ReorderEnum(QualifiedName),
    CommentEnum(QualifiedName),
    CreateOpaque(OpaqueKind, QualifiedName),
    DropOpaque(OpaqueKind, QualifiedName),
    AlterOpaque(OpaqueKind, QualifiedName),
    RenameOpaque {
        kind: OpaqueKind,
        from: QualifiedName,
        to: QualifiedName,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColumnAspect {
    Type {
        from: String,
        to: String,
    },
    Nullable(bool),
    Default {
        from: Option<String>,
        to: Option<String>,
    },
    Identity,
    Generated,
    Collation,
    /// Engine-specific clauses kept as text.
    Extra,
    Comment,
}

impl Action {
    pub fn is_drop(&self) -> bool {
        matches!(
            self,
            Self::DropTable(_)
                | Self::DropColumn { .. }
                | Self::DropConstraint { .. }
                | Self::DropIndex { .. }
                | Self::DropEnum(_)
                | Self::DropEnumValue { .. }
                | Self::DropOpaque(..)
        )
    }
}

/// Sentence shown to the user.
impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guess = |inferred: &bool| if *inferred { " (deducido)" } else { "" };
        match self {
            Self::CreateTable(name) => write!(f, "Crear la tabla «{name}»"),
            Self::DropTable(name) => write!(f, "Eliminar la tabla «{name}»"),
            Self::RenameTable { from, to, inferred } => {
                let guess = guess(inferred);
                write!(f, "Renombrar la tabla «{from}» a «{to}»{guess}")
            }
            Self::AlterTableOptions(name) => write!(f, "Cambiar las opciones de «{name}»"),
            Self::CommentTable(name) => write!(f, "Cambiar el comentario de «{name}»"),
            Self::AddColumn { table, column } => write!(f, "Añadir «{column}» a «{table}»"),
            Self::DropColumn { table, column } => write!(f, "Eliminar «{column}» de «{table}»"),
            Self::RenameColumn {
                table,
                from,
                to,
                inferred,
            } => {
                let guess = guess(inferred);
                write!(f, "Renombrar «{from}» a «{to}» en «{table}»{guess}")
            }
            Self::AlterColumn {
                table,
                column,
                aspect,
            } => write!(f, "Cambiar {aspect} de «{table}.{column}»"),
            Self::AddConstraint { table, constraint } => {
                write!(f, "Añadir la restricción «{constraint}» a «{table}»")
            }
            Self::DropConstraint { table, constraint } => {
                write!(f, "Eliminar la restricción «{constraint}» de «{table}»")
            }
            Self::AlterConstraint { table, constraint } => {
                write!(f, "Cambiar la restricción «{constraint}» de «{table}»")
            }
            Self::RenameConstraint { table, from, to } => {
                write!(f, "Renombrar la restricción «{from}» a «{to}» en «{table}»")
            }
            Self::CreateIndex { table, index } => {
                write!(f, "Crear el índice «{index}» en «{table}»")
            }
            Self::DropIndex { table, index } => {
                write!(f, "Eliminar el índice «{index}» de «{table}»")
            }
            Self::AlterIndex { table, index } => {
                write!(f, "Cambiar el índice «{index}» de «{table}»")
            }
            Self::RenameIndex { table, from, to } => {
                write!(f, "Renombrar el índice «{from}» a «{to}» en «{table}»")
            }
            Self::CreateEnum(name) => write!(f, "Crear el tipo «{name}»"),
            Self::DropEnum(name) => write!(f, "Eliminar el tipo «{name}»"),
            Self::RenameEnum { from, to } => write!(f, "Renombrar el tipo «{from}» a «{to}»"),
            Self::AddEnumValue { name, value } => write!(f, "Añadir «{value}» a «{name}»"),
            Self::DropEnumValue { name, value } => write!(f, "Quitar «{value}» de «{name}»"),
            Self::ReorderEnum(name) => write!(f, "Reordenar los valores de «{name}»"),
            Self::CommentEnum(name) => write!(f, "Cambiar el comentario de «{name}»"),
            Self::CreateOpaque(kind, name) => write!(f, "Crear {} «{name}»", opaque_label(kind)),
            Self::DropOpaque(kind, name) => write!(f, "Eliminar {} «{name}»", opaque_label(kind)),
            Self::AlterOpaque(kind, name) => write!(f, "Cambiar {} «{name}»", opaque_label(kind)),
            Self::RenameOpaque { kind, from, to } => {
                write!(f, "Renombrar {} «{from}» a «{to}»", opaque_label(kind))
            }
        }
    }
}

impl fmt::Display for ColumnAspect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Type { from, to } => write!(f, "el tipo ({from} → {to})"),
            Self::Nullable(true) => f.write_str("la obligatoriedad (admite NULL)"),
            Self::Nullable(false) => f.write_str("la obligatoriedad (NOT NULL)"),
            Self::Default { .. } => f.write_str("el valor por defecto"),
            Self::Identity => f.write_str("la numeración automática"),
            Self::Generated => f.write_str("el cálculo"),
            Self::Collation => f.write_str("el orden de texto"),
            Self::Extra => f.write_str("las cláusulas propias del motor"),
            Self::Comment => f.write_str("el comentario"),
        }
    }
}

pub(crate) fn opaque_label(kind: &OpaqueKind) -> &str {
    match kind {
        OpaqueKind::Schema => "el esquema",
        OpaqueKind::Extension => "la extensión",
        OpaqueKind::Other(name) => name,
        OpaqueKind::Sequence => "la secuencia",
        OpaqueKind::Type => "el tipo",
        OpaqueKind::Function => "la función",
        OpaqueKind::Aggregate => "la función de agregado",
        OpaqueKind::Table => "la tabla",
        OpaqueKind::PartitionedTable => "la tabla particionada",
        OpaqueKind::Partition => "la partición",
        OpaqueKind::ForeignTable => "la tabla externa",
        OpaqueKind::VirtualTable => "la tabla virtual",
        OpaqueKind::View => "la vista",
        OpaqueKind::MaterializedView => "la vista materializada",
        OpaqueKind::Constraint => "la restricción",
        OpaqueKind::PartitionAttachment => "el rango de la partición",
        OpaqueKind::Index => "el índice",
        OpaqueKind::ForeignKey => "la clave foránea",
        OpaqueKind::Statistics => "las estadísticas",
        OpaqueKind::Rule => "la regla",
        OpaqueKind::Trigger => "el trigger",
        OpaqueKind::Policy => "la política de acceso",
        OpaqueKind::Setting => "el ajuste",
        OpaqueKind::Comment => "el comentario",
    }
}
