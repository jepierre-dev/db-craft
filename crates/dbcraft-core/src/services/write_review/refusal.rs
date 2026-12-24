use std::fmt;

use super::{MAX_WRITE_BYTES, MAX_WRITE_STATEMENTS};

/// Why a proposal does not get as far as the user. It never repeats the SQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlRefusal {
    /// From 1. `None` when it is about the whole text.
    pub statement: Option<usize>,
    pub reason: RefusalReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalReason {
    Empty,
    TooLong,
    TooManyStatements,
    ControlCharacter,
    LoneCarriageReturn,
    NestedComment,
    EscapedName,
    Parameter,
    OnlyReads,
    Transaction,
    OutsideTransaction,
    Settings,
    Files,
    RunsCode,
    ForbiddenFunction,
    Permissions,
    SystemTable,
    HiddenWrite,
    Temporary,
    NotInThisEngine,
    NotAdmitted,
}

impl From<RefusalReason> for SqlRefusal {
    fn from(reason: RefusalReason) -> Self {
        Self {
            statement: None,
            reason,
        }
    }
}

impl std::error::Error for SqlRefusal {}

impl fmt::Display for SqlRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(number) = self.statement {
            write!(f, "Sentencia {number}: ")?;
        }
        self.reason.fmt(f)
    }
}

impl fmt::Display for RefusalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Empty => "no hay ninguna sentencia que ejecutar.",
            Self::TooLong => {
                return write!(
                    f,
                    "el SQL pasa de {MAX_WRITE_BYTES} bytes: es demasiado para que una persona \
                     lo revise."
                )
            }
            Self::TooManyStatements => {
                return write!(
                    f,
                    "hay más de {MAX_WRITE_STATEMENTS} sentencias: son demasiadas para que una \
                     persona las revise."
                )
            }
            Self::ControlCharacter => "el texto tiene caracteres de control, que no se ven.",
            Self::LoneCarriageReturn => {
                "hay un retorno de carro suelto. Usa saltos de línea normales."
            }
            Self::NestedComment => {
                "hay un comentario dentro de otro. SQLite termina los dos en el primer «*/»."
            }
            Self::EscapedName => "un nombre U&\"…\" no deja ver cuál es. Escríbelo tal cual.",
            Self::Parameter => "hay parámetros sin valor. Escribe los valores en el SQL.",
            Self::OnlyReads => "no escribe nada. Para leer usa la herramienta de lectura.",
            Self::Transaction => {
                "la transacción la abre y la cierra DB Craft. Quita esa orden: si algo falla, se \
                 deshace todo."
            }
            Self::OutsideTransaction => {
                "no puede ejecutarse dentro de una transacción, así que no se podría deshacer."
            }
            Self::Settings => "aquí no se cambian los ajustes de la sesión ni de la base.",
            Self::Files => "aquí no se leen ni se escriben archivos, ni se abren otras bases.",
            Self::RunsCode => {
                "las funciones, los procedimientos, los triggers y las reglas ejecutan código que \
                 no se puede juzgar en esta ventana."
            }
            Self::ForbiddenFunction => {
                "usa una función que no se permite a los agentes: las que tocan archivos, otras \
                 sesiones u otros servidores, las que ejecutan SQL escrito dentro de un texto, o \
                 «setval», que no se puede deshacer: usa ALTER SEQUENCE … RESTART."
            }
            Self::Permissions => "los roles, los permisos y los dueños no se cambian desde aquí.",
            Self::SystemTable => "las tablas internas del motor no se cambian desde aquí.",
            Self::HiddenWrite => {
                "parece cambiar filas dentro de lo que crea, y nadie las contaría. Hazlo en dos \
                 sentencias. Si es el nombre de una columna, escríbelo entre comillas."
            }
            Self::Temporary => {
                "lo temporal desaparece en cuanto termina el cambio. Usa un WITH o una tabla normal."
            }
            Self::NotInThisEngine => "este motor no tiene esa sentencia.",
            Self::NotAdmitted => "esta clase de sentencia no se admite aquí.",
        };
        f.write_str(text)
    }
}
