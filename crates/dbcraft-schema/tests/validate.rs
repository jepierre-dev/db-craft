mod common;

use common::*;
use dbcraft_core::domain::schema::{OpaqueKind, SchemaModel};
use dbcraft_core::EngineKind::{Postgres, Sqlite};
use dbcraft_schema::{validate, Severity};

fn errors(model: &SchemaModel) -> Vec<String> {
    let problems = validate(model).into_iter();
    let errors = problems.filter(|p| p.severity == Severity::Error);
    errors.map(|p| p.message).collect()
}

fn shop() -> SchemaModel {
    let customers = table(Postgres, name("public", "customers"), &["id integer"]);
    let mut orders = table(
        Postgres,
        name("public", "orders"),
        &["id integer", "customer integer"],
    );
    orders.constraints.push(foreign_key(
        &["customer"],
        name("public", "customers"),
        &["id"],
    ));
    model(Postgres, vec![customers, orders])
}

#[test]
fn a_correct_schema_has_no_problems() {
    assert_eq!(validate(&shop()), []);
}

#[test]
fn explains_every_kind_of_broken_foreign_key() {
    for (columns, target, referenced, expected) in [
        (
            &["nope"][..],
            "customers",
            &["id"][..],
            "«nope» no existe en «public.orders»",
        ),
        (
            &["customer"],
            "customers",
            &["nope"],
            "«nope» no existe en «public.customers»",
        ),
        (
            &["customer"],
            "nope",
            &["id"],
            "«public.nope», que no existe",
        ),
        (
            &["id", "customer"],
            "customers",
            &["id"],
            "usa 2 columnas, pero apunta a 1",
        ),
    ] {
        let mut model = shop();
        let broken = foreign_key(columns, name("public", target), referenced);
        let id = broken.id.clone();
        model.tables[1].constraints[1] = broken;
        let problems = validate(&model);
        assert_eq!(problems[0].object, id);
        assert!(problems[0].message.contains(expected), "{problems:?}");
    }
}

#[test]
fn referenced_columns_have_to_be_unique() {
    let mut model = shop();
    model.tables[0].constraints.clear();
    assert_eq!(errors(&model).len(), 1);
    model.engine = Sqlite;
    let problems = validate(&model);
    assert_eq!(problems[0].severity, Severity::Warning);
}

#[test]
fn a_foreign_key_can_point_to_a_table_kept_as_text() {
    let mut model = shop();
    model.tables.remove(0);
    assert_eq!(errors(&model).len(), 1);
    let partitioned = OpaqueKind::PartitionedTable;
    model
        .opaque
        .push(opaque(partitioned, name("public", "customers"), "..."));
    assert_eq!(errors(&model), Vec::<String>::new());
}

#[test]
fn names_repeat_according_to_the_rules_of_each_engine() {
    let tables = |engine| {
        let upper = table(engine, name("s", "Users"), &["id integer", "ID integer"]);
        let lower = table(engine, name("s", "users"), &["id integer"]);
        model(engine, vec![upper, lower])
    };
    assert_eq!(errors(&tables(Postgres)), Vec::<String>::new());
    assert_eq!(errors(&tables(Sqlite)).len(), 2, "a table and a column");

    let mut same_schema = shop();
    same_schema.tables[0].name = name("public", "orders");
    assert!(errors(&same_schema)[0].contains("«public.orders» está repetido"));
    same_schema.tables[0].name = name("other", "orders");
    assert!(!errors(&same_schema).iter().any(|e| e.contains("repetido")));
}
