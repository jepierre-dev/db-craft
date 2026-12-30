use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tool {
    ListConnections,
    DescribeSchema,
    DrawDiagram,
    RunReadQuery,
    ExplainQuery,
    DraftMigration,
    ProposeWrite,
    CheckWrite,
}

impl Tool {
    const ALL: [Self; 8] = [
        Self::ListConnections,
        Self::DescribeSchema,
        Self::DrawDiagram,
        Self::RunReadQuery,
        Self::ExplainQuery,
        Self::DraftMigration,
        Self::ProposeWrite,
        Self::CheckWrite,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ListConnections => "list_connections",
            Self::DescribeSchema => "describe_schema",
            Self::DrawDiagram => "draw_diagram",
            Self::RunReadQuery => "run_read_query",
            Self::ExplainQuery => "explain_query",
            Self::DraftMigration => "draft_migration",
            Self::ProposeWrite => "propose_write",
            Self::CheckWrite => "check_write",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    fn title(self) -> &'static str {
        match self {
            Self::ListConnections => "Ver conexiones permitidas",
            Self::DescribeSchema => "Ver el esquema",
            Self::DrawDiagram => "Dibujar un diagrama",
            Self::RunReadQuery => "Consultar filas",
            Self::ExplainQuery => "Ver el plan de una consulta",
            Self::DraftMigration => "Redactar una migración",
            Self::ProposeWrite => "Proponer un cambio",
            Self::CheckWrite => "Ver qué pasó con una propuesta",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::ListConnections => {
                "Devuelve las conexiones de DB Craft que el usuario deja usar, con su motor, su \
                 entorno, su grupo si tiene uno y su permiso: «schema» (solo la estructura), \
                 «read» (también filas) o «write» (además, proponer cambios)."
            }
            Self::DescribeSchema => {
                "Describe tablas, columnas, claves, índices, enumerados y demás objetos de una \
                 base de datos, por orden alfabético y por páginas. No lee filas."
            }
            Self::DrawDiagram => {
                "Devuelve un diagrama entidad-relación en Mermaid con las tablas, sus claves y \
                 sus relaciones. Se puede limitar a un esquema o a una tabla y sus vecinas. Dice \
                 lo que queda fuera. No lee filas."
            }
            Self::RunReadQuery => {
                "Ejecuta una sola consulta SELECT, VALUES, TABLE o WITH y devuelve sus filas. El \
                 motor rechaza cualquier escritura. Avisa si el resultado está recortado: en ese \
                 caso filtra o agrega en SQL en lugar de pedirlo todo. Necesita permiso «read»."
            }
            Self::ExplainQuery => {
                "Devuelve el plan de ejecución estimado de una consulta de lectura, sin \
                 ejecutarla. Necesita permiso «read»."
            }
            Self::DraftMigration => {
                "Redacta el SQL que lleva la estructura de una base de datos a la de otra, o el \
                 que la crea desde cero si no se indica «current_connection». Explica cada paso, su riesgo, lo que se perdería y lo que no puede hacer. No ejecuta nada: es \
                 un borrador para que lo revise una persona. No lee filas."
            }
            Self::ProposeWrite => {
                "Propone un cambio de filas o de estructura. DB Craft se lo enseña al usuario y \
                 solo lo ejecuta si lo aprueba, en una transacción: todo o nada. Espera la \
                 respuesta unos segundos; si aún no la hay, devuelve «pending» y un \
                 identificador para check_write. Úsala solo si el usuario ha pedido el cambio. No \
                 admite órdenes de transacción, funciones, triggers, DO, CALL, roles ni permisos. \
                 En producción no ejecuta nada: devuelve el SQL para dárselo al usuario. Necesita \
                 permiso «write»."
            }
            Self::CheckWrite => {
                "Dice cómo va una propuesta de propose_write hecha en esta sesión, y espera unos \
                 segundos si el usuario aún no ha respondido. No propone nada de nuevo."
            }
        }
    }

    fn input_schema(self) -> Value {
        let connection = json!({
            "type": "string",
            "description": "Identificador o nombre exacto, como aparece en list_connections."
        });
        let sql =
            json!({ "type": "string", "description": "Una única sentencia, sin parámetros." });
        let timeout = json!({
            "type": "integer", "minimum": 1,
            "description": "Segundos como máximo. 15 si no se indica; nunca más de 30."
        });
        let (properties, required) = match self {
            Self::ListConnections => (json!({}), json!([])),
            Self::DescribeSchema => (
                json!({
                    "connection": connection,
                    "filter": {
                        "type": "string",
                        "description": "Solo los objetos cuyo nombre, con su esquema, contiene \
                            este texto. No distingue mayúsculas."
                    },
                    "detail": {
                        "type": "string", "enum": ["names", "full"],
                        "description": "«names» da solo los nombres, útil para empezar en una \
                            base grande. «full», lo normal, también la estructura."
                    },
                    "include_definitions": {
                        "type": "boolean",
                        "description": "Incluye el SQL de vistas, funciones, triggers y otros \
                            objetos."
                    },
                    "offset": {
                        "type": "integer", "minimum": 0,
                        "description": "Objetos que se saltan: el «next_offset» anterior."
                    },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                }),
                json!(["connection"]),
            ),
            Self::DrawDiagram => (
                json!({
                    "connection": connection,
                    "schema": { "type": "string", "description": "Solo las tablas de este esquema." },
                    "table": {
                        "type": "string",
                        "description": "Solo esta tabla y sus vecinas. Admite «esquema.tabla»."
                    },
                    "levels": {
                        "type": "integer", "minimum": 0, "maximum": 5,
                        "description": "Con «table», a cuántas relaciones de distancia llegar. 1 \
                            si no se indica."
                    },
                    "columns": {
                        "type": "string", "enum": ["keys", "all"],
                        "description": "«keys», lo normal, dibuja solo las columnas de las claves."
                    },
                    "max_tables": {
                        "type": "integer", "minimum": 1,
                        "description": "40 si no se indica; nunca más de 150."
                    }
                }),
                json!(["connection"]),
            ),
            Self::RunReadQuery => (
                json!({
                    "connection": connection,
                    "sql": sql,
                    "max_rows": {
                        "type": "integer", "minimum": 1,
                        "description": "100 si no se indica; nunca más de 1000."
                    },
                    "timeout_seconds": timeout
                }),
                json!(["connection", "sql"]),
            ),
            Self::ExplainQuery => (
                json!({ "connection": connection, "sql": sql, "timeout_seconds": timeout }),
                json!(["connection", "sql"]),
            ),
            Self::DraftMigration => (
                json!({
                    "wanted_connection": {
                        "type": "string",
                        "description": "Conexión que ya tiene la estructura deseada."
                    },
                    "current_connection": {
                        "type": "string",
                        "description": "Conexión que habría que cambiar, del mismo motor."
                    },
                    "engine": {
                        "type": "string", "enum": ["postgres", "sqlite"],
                        "description": "Solo para crear desde cero: motor de destino. El de \
                            «wanted_connection» si no se indica."
                    }
                }),
                json!(["wanted_connection"]),
            ),
            Self::ProposeWrite => (
                json!({
                    "connection": connection,
                    "sql": {
                        "type": "string",
                        "description": "Una o varias sentencias completas, separadas por «;» y \
                            sin parámetros. En SQLite no se admite volver a crear una tabla de la \
                            que dependen filas de otras (DROP TABLE): usa ALTER TABLE. El usuario las verá tal cual: 16000 bytes y 50 \
                            sentencias como mucho."
                    },
                    "max_rows": {
                        "type": "integer", "minimum": 1,
                        "description": "Filas que pueden cambiar, como mucho, entre todas las \
                            sentencias. Si cambian más, se deshace todo. Cuentan también las que \
                            cambian en cascada, por triggers o reglas, las que quita un REPLACE y \
                            las de las tablas internas de texto completo. Obligatorio con INSERT, \
                            UPDATE, DELETE y MERGE."
                    },
                    "reason": {
                        "type": "string", "maxLength": 300,
                        "description": "Para qué es el cambio, en una frase para el usuario."
                    }
                }),
                json!(["connection", "sql"]),
            ),
            Self::CheckWrite => (
                json!({
                    "proposal": {
                        "type": "string",
                        "description": "Identificador que devolvió propose_write."
                    }
                }),
                json!(["proposal"]),
            ),
        };
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        })
    }
}

/// Always the same and in the same order, whatever the permissions are.
pub(crate) fn definitions() -> Vec<Value> {
    let describe = |tool: Tool| {
        let proposes = tool == Tool::ProposeWrite;
        json!({
            "name": tool.name(),
            "title": tool.title(),
            "description": tool.description(),
            "inputSchema": tool.input_schema(),
            "annotations": {
                "readOnlyHint": !proposes,
                "destructiveHint": proposes,
                "idempotentHint": !proposes,
                "openWorldHint": false
            }
        })
    };
    Tool::ALL.into_iter().map(describe).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Limits;
    use dbcraft_core::services::write_review::{MAX_WRITE_BYTES, MAX_WRITE_STATEMENTS};

    #[test]
    fn the_descriptions_state_the_real_limits() {
        let limits = Limits::default();
        let text = json!(definitions()).to_string();
        for expected in [
            format!(
                "{} si no se indica; nunca más de {}.",
                limits.default_rows, limits.max_rows
            ),
            format!(
                "{} si no se indica; nunca más de {}.",
                limits.default_timeout.as_secs(),
                limits.max_timeout.as_secs()
            ),
            format!("{MAX_WRITE_BYTES} bytes y {MAX_WRITE_STATEMENTS} sentencias"),
            format!("\"maxLength\":{}", limits.max_reason_chars),
        ] {
            assert!(text.contains(&expected), "{expected}");
        }
    }
}
