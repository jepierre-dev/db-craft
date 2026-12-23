use dbcraft_core::domain::schema::{
    Constraint, ConstraintKind, ForeignKey, Index, IndexKey, IndexPart, OpaqueKind, OpaqueObject,
    QualifiedName, ReferentialAction,
};
use tokio_postgres::Row;

use crate::schema_reader::Ids;
use crate::schema_relation::{quote, Relation};

/// Column of a `NOT NULL ... NOT VALID` constraint, which still lets existing NULLs be.
pub(crate) fn unvalidated_not_null(row: &Row) -> Option<String> {
    let kind: &str = row.get(3);
    let columns: Option<Vec<String>> = row.get(4);
    columns.filter(|_| kind == "n")?.pop()
}

pub(crate) fn read_constraint(
    row: &Row,
    relation: &mut Relation,
    ids: &Ids,
    opaque: &mut Vec<OpaqueObject>,
) {
    let name: String = row.get(2);
    let contype: String = row.get(3);
    let definition: String = row.get(11);
    let simple: Option<String> = row.get(12);
    let id = ids.id(
        &format!("constraint{}", row.get::<_, u32>(0)),
        &format!("{}!{name}", relation.name),
    );
    let columns = || row.get::<_, Option<Vec<String>>>(4).unwrap_or_default();
    let kind = match contype.as_str() {
        "p" => Some(ConstraintKind::PrimaryKey { columns: columns() }),
        "u" => Some(ConstraintKind::Unique { columns: columns() }),
        "c" => row
            .get::<_, Option<String>>(10)
            .map(|expression| ConstraintKind::Check { expression }),
        "f" => Some(ConstraintKind::ForeignKey(ForeignKey {
            columns: columns(),
            referenced_table: QualifiedName::new(
                row.get::<_, Option<String>>(5).unwrap_or_default(),
                row.get::<_, Option<String>>(6).unwrap_or_default(),
            ),
            referenced_columns: row.get::<_, Option<Vec<String>>>(7).unwrap_or_default(),
            on_delete: action(row.get(8)),
            on_update: action(row.get(9)),
        })),
        _ => None,
    };
    match kind {
        Some(kind) if relation.is_modeled() => relation.constraints.push(Constraint {
            id,
            name: Some(name),
            kind,
            native: Some(definition).filter(|d| Some(d) != simple.as_ref()),
        }),
        _ => opaque.push(OpaqueObject {
            id,
            kind: if contype == "f" {
                OpaqueKind::ForeignKey
            } else {
                OpaqueKind::Constraint
            },
            definition: Some(format!(
                "ALTER TABLE {} ADD CONSTRAINT {} {definition}",
                relation.target,
                quote(&name)
            )),
            name: QualifiedName::new(relation.name.schema.clone(), name),
            parent: Some(relation.name.clone()),
        }),
    }
}

fn action(code: &str) -> ReferentialAction {
    match code {
        "r" => ReferentialAction::Restrict,
        "c" => ReferentialAction::Cascade,
        "n" => ReferentialAction::SetNull,
        "d" => ReferentialAction::SetDefault,
        _ => ReferentialAction::NoAction,
    }
}

pub(crate) fn read_index(
    row: &Row,
    relation: Option<&mut Relation>,
    ids: &Ids,
    opaque: &mut Vec<OpaqueObject>,
) {
    let name: String = row.get(2);
    let schema: String = row.get(3);
    let is_valid: bool = row.get(6);
    let definition: String = row.get(9);
    let full_name = QualifiedName::new(schema.clone(), name.clone());
    let id = ids.id(
        &format!("rel{}", row.get::<_, u32>(0)),
        &format!("index:{full_name}"),
    );
    let Some(relation) = relation.filter(|r| r.is_modeled() && is_valid) else {
        opaque.push(OpaqueObject {
            id,
            kind: OpaqueKind::Index,
            name: full_name,
            parent: Some(QualifiedName::new(schema, row.get::<_, String>(4))),
            definition: Some(definition),
        });
        return;
    };

    let method: String = row.get(7);
    let predicate: Option<String> = row.get(8);
    let names: Vec<Option<String>> = row.get(11);
    let texts: Vec<String> = row.get(12);
    let descending: Vec<bool> = row.get(13);
    let simple = simple_definition(row.get(10), &texts, &descending, &predicate);
    let keys = names.into_iter().zip(texts);
    let parts = keys.zip(descending).map(|((column, text), descending)| {
        let key = match column {
            Some(column) => IndexKey::Column(column),
            None => IndexKey::Expression(text),
        };
        IndexPart { key, descending }
    });
    relation.indexes.push(Index {
        id,
        name,
        unique: row.get(5),
        parts: parts.collect(),
        predicate,
        method: Some(method).filter(|m| m != "btree"),
        native: Some(definition).filter(|d| *d != simple),
    });
}

/// What `pg_get_indexdef` would print if the index had nothing beyond the modeled fields.
fn simple_definition(
    head: &str,
    texts: &[String],
    descending: &[bool],
    predicate: &Option<String>,
) -> String {
    let parts: Vec<String> = texts
        .iter()
        .zip(descending)
        .map(|(text, descending)| {
            let order = if *descending { " DESC" } else { "" };
            format!("{text}{order}")
        })
        .collect();
    let filter = predicate
        .as_ref()
        .map(|p| format!(" WHERE {p}"))
        .unwrap_or_default();
    format!("{head}{}){filter}", parts.join(", "))
}
