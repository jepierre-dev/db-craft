use dbcraft_core::domain::schema::{EnumType, ObjectId, OpaqueKind, SchemaModel};
use dbcraft_core::EngineKind;

use super::tables::comment_on;
use super::{Context, Phase, Statements};
use crate::diff::Action;
use crate::sql_text::{quote, quote_qualified, string_literal};

/// Enums and the objects that are kept as text.
pub(super) fn statements(context: &Context<'_>, object: &ObjectId, action: &Action) -> Statements {
    let to = context.to;
    let one = |phase, sql: String| Some(vec![(phase, sql)]);
    match action {
        Action::CreateEnum(_) => {
            let item = find_enum(to, object)?;
            let values = item.values.iter().map(|v| literal(v));
            let values = values.collect::<Vec<_>>().join(", ");
            let name = quote_qualified(&item.name);
            let sql = format!("CREATE TYPE {name} AS ENUM ({values})");
            let mut all = vec![(Phase::Prerequisite, sql)];
            if let Some(comment) = &item.comment {
                all.push((Phase::Comment, comment_on("TYPE", &name, Some(comment))));
            }
            Some(all)
        }
        Action::DropEnum(name) => one(
            Phase::DropType,
            format!("DROP TYPE {}", quote_qualified(name)),
        ),
        Action::RenameEnum { from, to } => {
            let mut sql = format!("ALTER TYPE {} ", quote_qualified(from));
            // Both at once would need two statements, and the first one changes the name.
            if from.schema == to.schema {
                sql.push_str(&format!("RENAME TO {}", quote(&to.name)));
            } else if from.name == to.name {
                sql.push_str(&format!("SET SCHEMA {}", quote(&to.schema)));
            } else {
                return None;
            }
            one(Phase::Rename, sql)
        }
        Action::AddEnumValue { name, value } => {
            let item = find_enum(to, object)?;
            let position = item.values.iter().position(|v| v == value)?;
            let place = match position.checked_sub(1) {
                Some(previous) => format!(" AFTER {}", literal(&item.values[previous])),
                None => item
                    .values
                    .get(1)
                    .map(|next| format!(" BEFORE {}", literal(next)))
                    .unwrap_or_default(),
            };
            let name = quote_qualified(name);
            let sql = format!("ALTER TYPE {name} ADD VALUE {}{place}", literal(value));
            one(Phase::Prerequisite, sql)
        }
        Action::CommentEnum(name) => {
            let comment = find_enum(to, object)?.comment.as_deref();
            let sql = comment_on("TYPE", &quote_qualified(name), comment);
            one(Phase::Comment, sql)
        }
        Action::CreateOpaque(kind, _) => {
            let definition = to.opaque.iter().find(|o| &o.id == object)?;
            let sql = definition.definition.as_deref()?;
            let phase = match kind {
                kind if *kind < OpaqueKind::Function => Phase::Prerequisite,
                kind if kind.is_table_like() => Phase::CreateTable,
                _ => Phase::Code,
            };
            one(phase, sql.trim_end().trim_end_matches(';').to_string())
        }
        Action::DropOpaque(kind, name) => {
            let kind = droppable(kind)?;
            one(
                Phase::Detach,
                format!("DROP {kind} {}", quote_qualified(name)),
            )
        }
        _ => None,
    }
}

/// Kinds that can be dropped by name alone. A function, for example, also needs its arguments,
/// and a PostgreSQL trigger its table.
fn droppable(kind: &OpaqueKind) -> Option<&'static str> {
    match kind {
        OpaqueKind::View => Some("VIEW"),
        OpaqueKind::MaterializedView => Some("MATERIALIZED VIEW"),
        _ => None,
    }
}

fn find_enum<'a>(model: &'a SchemaModel, id: &ObjectId) -> Option<&'a EnumType> {
    model.enums.iter().find(|e| &e.id == id)
}

fn literal(text: &str) -> String {
    string_literal(text, EngineKind::Postgres)
}
