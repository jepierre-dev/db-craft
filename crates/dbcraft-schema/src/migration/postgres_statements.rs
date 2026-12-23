use dbcraft_core::domain::schema::{OpaqueKind, OpaqueObject, QualifiedName};
use dbcraft_core::services::sql_lexer::tokenize;

use crate::sql_text::{quote, quote_qualified};

/// Statement that undoes the creation of an object, if it is known. Those that may have gone
/// away with the table they served use `IF EXISTS`.
pub(crate) fn drop_statement(object: &OpaqueObject) -> Option<String> {
    let name = quote_qualified(&object.name);
    let own = quote(&object.name.name);
    let parent = object.parent.as_ref().map(quote_qualified);
    let definition = object.definition.as_deref().unwrap_or_default();
    Some(match &object.kind {
        OpaqueKind::Schema => format!("DROP SCHEMA {own}"),
        OpaqueKind::Extension => format!("DROP EXTENSION {own}"),
        OpaqueKind::Sequence => format!("DROP SEQUENCE IF EXISTS {name}"),
        OpaqueKind::Type if definition.starts_with("CREATE DOMAIN") => {
            format!("DROP DOMAIN {name}")
        }
        OpaqueKind::Type => format!("DROP TYPE {name}"),
        OpaqueKind::Function => format!("DROP ROUTINE {}", with_arguments(&object.name)),
        OpaqueKind::Aggregate => format!("DROP AGGREGATE {}", with_arguments(&object.name)),
        OpaqueKind::Table | OpaqueKind::PartitionedTable | OpaqueKind::Partition => {
            format!("DROP TABLE IF EXISTS {name}")
        }
        OpaqueKind::ForeignTable => format!("DROP FOREIGN TABLE {name}"),
        OpaqueKind::View => format!("DROP VIEW {name}"),
        OpaqueKind::MaterializedView => format!("DROP MATERIALIZED VIEW {name}"),
        OpaqueKind::Constraint | OpaqueKind::ForeignKey => {
            format!("ALTER TABLE {} DROP CONSTRAINT {own}", parent?)
        }
        OpaqueKind::Index => format!("DROP INDEX IF EXISTS {name}"),
        OpaqueKind::Statistics => format!("DROP STATISTICS IF EXISTS {name}"),
        OpaqueKind::Rule => format!("DROP RULE {own} ON {}", parent?),
        OpaqueKind::Trigger => format!("DROP TRIGGER {own} ON {}", parent?),
        OpaqueKind::Policy => format!("DROP POLICY {own} ON {}", parent?),
        OpaqueKind::Setting => undo_setting(definition)?,
        OpaqueKind::Comment => {
            let tokens = tokenize(definition);
            // The text of the comment is a single string, so the last `IS` is the right one.
            let is = tokens.iter().rfind(|t| t.is_word(definition, "IS"))?;
            format!("{} NULL", &definition[..is.end])
        }
        OpaqueKind::Other(_) | OpaqueKind::PartitionAttachment | OpaqueKind::VirtualTable => {
            return None
        }
    })
}

/// Functions are named with their arguments: `area(w integer, h integer)`.
fn with_arguments(name: &QualifiedName) -> String {
    let (own, arguments) = name.name.split_once('(').unwrap_or((&name.name, ")"));
    format!("{}.{}({arguments}", quote(&name.schema), quote(own))
}

fn undo_setting(definition: &str) -> Option<String> {
    for (done, undone) in [
        (" ENABLE ROW LEVEL SECURITY", " DISABLE ROW LEVEL SECURITY"),
        (" FORCE ROW LEVEL SECURITY", " NO FORCE ROW LEVEL SECURITY"),
        (" REPLICA IDENTITY FULL", " REPLICA IDENTITY DEFAULT"),
        (" REPLICA IDENTITY NOTHING", " REPLICA IDENTITY DEFAULT"),
    ] {
        if let Some(target) = definition.strip_suffix(done) {
            return Some(format!("{target}{undone}"));
        }
    }
    let (sequence, _) = definition.split_once(" OWNED BY ")?;
    let sequence = sequence.strip_prefix("ALTER SEQUENCE ")?;
    Some(format!("ALTER SEQUENCE {sequence} OWNED BY NONE"))
}

pub(crate) fn rename_statement(
    kind: &OpaqueKind,
    from: &QualifiedName,
    to: &QualifiedName,
) -> Option<String> {
    let word = match kind {
        OpaqueKind::View => "VIEW",
        OpaqueKind::MaterializedView => "MATERIALIZED VIEW",
        OpaqueKind::Sequence => "SEQUENCE",
        OpaqueKind::Index => "INDEX",
        OpaqueKind::Table | OpaqueKind::PartitionedTable | OpaqueKind::Partition => "TABLE",
        _ => return None,
    };
    let is_same_schema = from.schema == to.schema;
    is_same_schema.then(|| {
        let name = quote_qualified(from);
        format!("ALTER {word} {name} RENAME TO {}", quote(&to.name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbcraft_core::domain::schema::ObjectId;

    fn undo(kind: OpaqueKind, name: &str, definition: &str) -> String {
        let object = OpaqueObject {
            id: ObjectId::generate(),
            kind,
            name: QualifiedName::new("app", name),
            parent: Some(QualifiedName::new("app", "t")),
            definition: Some(definition.to_string()),
        };
        drop_statement(&object).unwrap_or_else(|| "?".to_string())
    }

    #[test]
    fn knows_how_to_undo_each_object() {
        for (kind, name, definition, expected) in [
            (
                OpaqueKind::Function,
                "f(a integer, b text)",
                "",
                "DROP ROUTINE \"app\".\"f\"(a integer, b text)",
            ),
            (
                OpaqueKind::Trigger,
                "touch",
                "",
                "DROP TRIGGER \"touch\" ON \"app\".\"t\"",
            ),
            (
                OpaqueKind::Type,
                "email",
                "CREATE DOMAIN app.email AS text",
                "DROP DOMAIN \"app\".\"email\"",
            ),
            (
                OpaqueKind::Comment,
                "x",
                "COMMENT ON INDEX app.i IS 'this IS it'",
                "COMMENT ON INDEX app.i IS NULL",
            ),
            (
                OpaqueKind::Setting,
                "x",
                "ALTER TABLE app.t ENABLE ROW LEVEL SECURITY",
                "ALTER TABLE app.t DISABLE ROW LEVEL SECURITY",
            ),
            (
                OpaqueKind::Setting,
                "x",
                "ALTER TABLE app.t CLUSTER ON i",
                "?",
            ),
        ] {
            assert_eq!(undo(kind, name, definition), expected);
        }
    }
}
