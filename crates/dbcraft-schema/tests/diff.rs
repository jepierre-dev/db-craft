mod common;

use common::*;
use dbcraft_core::domain::schema::{
    EnumType, Index, IndexKey, IndexPart, ObjectId, OpaqueKind, SchemaModel,
};
use dbcraft_core::EngineKind::{Postgres, Sqlite};
use dbcraft_schema::{diff, rename_column, rename_table, Action, ColumnAspect, Risk};

fn users() -> SchemaModel {
    let columns = [
        "id integer NOT NULL",
        "email character varying(50)",
        "age integer",
    ];
    let mut users = table(Postgres, name("public", "users"), &columns);
    users.constraints.push(check("(length(email) > 3)"));
    users.indexes.push(Index {
        id: ObjectId::generate(),
        name: "by_email".to_string(),
        unique: true,
        parts: vec![IndexPart {
            key: IndexKey::Expression("lower(email)".to_string()),
            descending: false,
        }],
        predicate: Some("(age IS NOT NULL)".to_string()),
        method: None,
        native: None,
    });
    let mut posts = table(
        Postgres,
        name("public", "posts"),
        &["id integer NOT NULL", "author integer"],
    );
    posts
        .constraints
        .push(foreign_key(&["author"], name("public", "users"), &["id"]));
    model(Postgres, vec![users, posts])
}

/// Gives every object the id it would have if it had been read from the database `origin`.
fn read_from(origin: &str, mut model: SchemaModel) -> SchemaModel {
    let mut next = 0;
    let mut new_id = |id: &mut ObjectId| {
        next += 1;
        *id = ObjectId::from_catalog(origin, &next.to_string());
    };
    for table in &mut model.tables {
        new_id(&mut table.id);
        table.columns.iter_mut().for_each(|c| new_id(&mut c.id));
        table.constraints.iter_mut().for_each(|c| new_id(&mut c.id));
        table.indexes.iter_mut().for_each(|i| new_id(&mut i.id));
    }
    model
}

#[test]
fn equal_schemas_from_different_databases_have_no_differences() {
    let (a, b) = (read_from("a", users()), read_from("b", users()));
    assert_eq!(diff(&a, &b).changes, []);
}

#[test]
fn renaming_everything_only_produces_renames() {
    let before = users();
    let mut after = before.clone();
    let (table, column) = (before.tables[0].id.clone(), &before.tables[0].columns);
    rename_table(&mut after, &table, "people");
    rename_column(&mut after, &table, &column[0].id, "number");
    rename_column(&mut after, &table, &column[1].id, "mail");
    rename_column(&mut after, &table, &column[2].id, "years");

    let changes = diff(&before, &after).changes;
    assert_eq!(changes.len(), 4, "{changes:#?}");
    for change in &changes {
        assert_eq!(change.risk, Risk::Caution);
        assert!(matches!(
            change.action,
            Action::RenameTable {
                inferred: false,
                ..
            } | Action::RenameColumn {
                inferred: false,
                ..
            }
        ));
    }
}

#[test]
fn renames_are_deduced_between_databases_but_marked_as_such() {
    let mut other = users();
    let (users_id, posts_id) = (other.tables[0].id.clone(), other.tables[1].id.clone());
    let email = other.tables[0].columns[1].id.clone();
    rename_column(&mut other, &users_id, &email, "mail");
    rename_table(&mut other, &posts_id, "articles");
    let changes = diff(&read_from("a", users()), &read_from("b", other)).changes;
    let inferred = changes.iter().filter(|c| {
        matches!(
            c.action,
            Action::RenameTable { inferred: true, .. }
                | Action::RenameColumn { inferred: true, .. }
        )
    });
    assert_eq!(inferred.count(), 2, "{changes:#?}");
    assert!(!changes.iter().any(|c| c.action.is_drop()));
}

#[test]
fn replacing_a_column_on_purpose_is_a_drop() {
    let before = read_from("a", users());
    let mut after = before.clone();
    // Same type as the one removed, but created by the user.
    after.tables[0].columns[2] = column(Postgres, "height integer");
    let result = diff(&before, &after);
    assert_eq!(result.risk(), Risk::Destructive);
    assert!(result
        .changes
        .iter()
        .any(|c| matches!(&c.action, Action::DropColumn { column, .. } if column == "age")));
}

#[test]
fn every_change_has_its_risk() {
    type Edit = fn(&mut SchemaModel);
    let cases: [(&str, Edit, Risk); 14] = [
        (
            "drop table",
            |m| drop(m.tables.remove(1)),
            Risk::Destructive,
        ),
        (
            "add table",
            |m| {
                m.tables
                    .push(table(Postgres, name("public", "x"), &["id integer"]))
            },
            Risk::Safe,
        ),
        (
            "add optional column",
            |m| m.tables[0].columns.push(column(Postgres, "x text")),
            Risk::Safe,
        ),
        (
            "add required column",
            |m| {
                m.tables[0]
                    .columns
                    .push(column(Postgres, "x text NOT NULL"))
            },
            Risk::Caution,
        ),
        (
            "widen a type",
            |m| {
                let id = m.tables[0].columns[1].id.clone();
                m.tables[0].columns[1] = column(Postgres, "email character varying(80)");
                m.tables[0].columns[1].id = id;
            },
            Risk::Safe,
        ),
        (
            "narrow a type",
            |m| m.tables[0].columns[1] = column(Postgres, "email character varying(5)"),
            Risk::Destructive,
        ),
        (
            "require a value",
            |m| m.tables[0].columns[2].nullable = false,
            Risk::Caution,
        ),
        (
            "stop requiring a value",
            |m| {
                m.tables[0].constraints.remove(0);
                m.tables[0].columns[0].nullable = true;
            },
            Risk::Caution,
        ),
        (
            "change a default",
            |m| m.tables[0].columns[2].default = Some("18".to_string()),
            Risk::Safe,
        ),
        (
            "change a check",
            |m| m.tables[0].constraints[1] = check("(length(email) > 9)"),
            Risk::Caution,
        ),
        (
            "drop a foreign key",
            |m| drop(m.tables[1].constraints.pop()),
            Risk::Caution,
        ),
        (
            "drop a unique index",
            |m| m.tables[0].indexes.clear(),
            Risk::Caution,
        ),
        (
            "add a view",
            |m| {
                let view = opaque(OpaqueKind::View, name("public", "v"), "CREATE VIEW v");
                m.opaque.push(view);
            },
            Risk::Safe,
        ),
        (
            "add a comment",
            |m| m.tables[0].comment = Some("x".to_string()),
            Risk::Safe,
        ),
    ];
    for (label, edit, risk) in cases {
        let before = users();
        let mut after = before.clone();
        edit(&mut after);
        let result = diff(&before, &after);
        assert!(!result.is_empty(), "{label}");
        assert_eq!(result.risk(), risk, "{label}: {:#?}", result.changes);
    }
}

#[test]
fn enum_values_can_be_added_but_not_removed_safely() {
    let with = |values: &[&str]| {
        let mut model = SchemaModel::empty(Postgres);
        model.enums.push(EnumType {
            id: ObjectId::from_catalog("a", "1"),
            name: name("public", "mood"),
            values: values.iter().map(|v| v.to_string()).collect(),
            comment: None,
        });
        model
    };
    let base = with(&["ok", "bad"]);
    assert_eq!(
        diff(&base, &with(&["ok", "so-so", "bad"])).risk(),
        Risk::Safe
    );
    assert_eq!(diff(&base, &with(&["bad", "ok"])).risk(), Risk::Caution);
    assert_eq!(diff(&base, &with(&["ok"])).risk(), Risk::Destructive);
}

#[test]
fn losing_a_table_kept_as_text_is_destructive() {
    let mut before = SchemaModel::empty(Sqlite);
    let notes = name("main", "notes");
    before.opaque.push(opaque(
        OpaqueKind::VirtualTable,
        notes,
        "CREATE VIRTUAL TABLE notes USING fts5(body)",
    ));
    let after = SchemaModel::empty(Sqlite);
    assert_eq!(diff(&before, &after).risk(), Risk::Destructive);
}

#[test]
fn a_schema_matches_its_own_conversion_to_another_engine() {
    let postgres = users();
    let sqlite = dbcraft_schema::convert(&postgres, Sqlite).model;
    let result = diff(&postgres, &sqlite);
    assert_eq!(result.changes, []);
}

#[test]
fn changes_are_described_in_spanish() {
    let before = users();
    let mut after = before.clone();
    after.tables[0].columns[2].nullable = false;
    let changes = diff(&before, &after).changes;
    assert!(matches!(
        changes[0].action,
        Action::AlterColumn {
            aspect: ColumnAspect::Nullable(false),
            ..
        }
    ));
    assert_eq!(
        changes[0].action.to_string(),
        "Cambiar la obligatoriedad (NOT NULL) de «public.users.age»"
    );
    assert_eq!(changes[0].risk.label(), "Cuidado");
}
