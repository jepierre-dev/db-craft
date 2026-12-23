mod common;

use common::{design, id};
use dbcraft_core::domain::schema::*;
use dbcraft_core::EngineKind;
use dbcraft_design::{loss_counts, Design, Edit, LossUnit};
use dbcraft_schema::plan_migration;

fn questions(design: &Design) -> Vec<(Option<String>, LossUnit)> {
    let (base, current) = (design.base(), design.current());
    let plan = plan_migration(base, current, MigrationOptions::default());
    let counts = loss_counts(base, current, &plan.destructive);
    assert_eq!(counts.len(), plan.destructive.len());
    counts.into_iter().map(|c| (c.sql, c.unit)).collect()
}

#[test]
fn each_loss_is_counted_in_the_terms_of_the_database() {
    let mut design = design(EngineKind::Postgres);
    let rename = |column: &str, name: &str| Edit::RenameColumn {
        column: id(column),
        name: name.into(),
    };
    design.apply(&rename("clientes/nombre", "apodo")).unwrap();
    design
        .apply(&Edit::DropColumn(id("clientes/nombre")))
        .unwrap();
    design.apply(&Edit::DropTable(id("pedidos"))).unwrap();
    let mut found = questions(&design);
    found.sort_by_key(|(sql, _)| sql.clone());
    let expected = [
        (
            r#"SELECT count("nombre") FROM "public"."clientes""#,
            LossUnit::Values,
        ),
        (r#"SELECT count(*) FROM "public"."pedidos""#, LossUnit::Rows),
    ];
    let expected = expected.map(|(sql, unit)| (Some(sql.to_string()), unit));
    assert_eq!(found, expected);
}

#[test]
fn a_removed_enum_value_is_looked_for_in_every_column() {
    let mut model = common::shop(EngineKind::Postgres);
    model.enums.push(EnumType {
        id: id("estado"),
        name: QualifiedName::new("public", "estado"),
        values: vec!["alta".into(), "d'baja".into()],
        comment: None,
    });
    let unused = Design::new(model.clone());
    let mut state = common::column(EngineKind::Postgres, "pedidos", "estado", "public.estado");
    state.column_type.logical = LogicalType::Other;
    model.tables[1].columns.push(state);
    let edit = Edit::SetEnumValues {
        enum_type: id("estado"),
        values: vec!["alta".into()],
    };
    for (mut design, expected) in [
        (unused, "SELECT 0"),
        (
            Design::new(model),
            r#"SELECT (SELECT count(*) FROM "public"."pedidos" WHERE "estado"::text IN ('d''baja'))"#,
        ),
    ] {
        design.apply(&edit).unwrap();
        assert_eq!(
            questions(&design),
            [(Some(expected.to_string()), LossUnit::Uses)]
        );
    }
}

#[test]
fn numbers_are_easy_to_read() {
    assert_eq!(LossUnit::Rows.describe(2_341), "2.341 filas");
    assert_eq!(LossUnit::Rows.describe(1), "1 fila");
    assert_eq!(
        LossUnit::Values.describe(1_234_567),
        "1.234.567 valores no nulos"
    );
    assert_eq!(LossUnit::Values.describe(120), "120 valores no nulos");
}

#[test]
fn what_goes_away_with_something_else_is_named() {
    let mut design = design(EngineKind::Sqlite);
    design.apply(&Edit::DropTable(id("clientes"))).unwrap();
    let lost = "«pedidos» pierde su clave foránea «pedidos_cliente_fkey» (cliente → clientes.id)";
    assert_eq!(design.dragged(), [lost]);
    design.undo();

    design
        .apply(&Edit::DropColumn(id("pedidos/cliente")))
        .unwrap();
    let dragged = design.dragged();
    assert_eq!(dragged.len(), 2, "{dragged:?}");
    assert!(dragged[1].contains("índice «pedidos_cliente»"));
    design.undo();

    design.apply(&Edit::DropTable(id("pedidos"))).unwrap();
    assert_eq!(
        design.dragged(),
        ["Se elimina el trigger «avisar» de «pedidos»"]
    );
    design.undo();

    // Asked for on its own: it is not a surprise.
    design
        .apply(&Edit::DropIndex(id("index:pedidos_cliente")))
        .unwrap();
    assert!(design.dragged().is_empty());
}
