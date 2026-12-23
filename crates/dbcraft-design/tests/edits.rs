mod common;

use common::*;
use dbcraft_core::domain::schema::*;
use dbcraft_core::EngineKind::{Postgres, Sqlite};
use dbcraft_design::{Design, Edit};
use dbcraft_schema::Severity;

fn error(design: &mut Design, edit: Edit) -> String {
    design.apply(&edit).unwrap_err().to_string()
}

fn named(engine: dbcraft_core::EngineKind, name: &str) -> QualifiedName {
    QualifiedName::new(schema(engine), name)
}

#[test]
fn a_new_table_starts_with_a_key_that_numbers_itself() {
    for engine in [Postgres, Sqlite] {
        let mut design = design(engine);
        let created = design.apply(&Edit::CreateTable(named(engine, " facturas ")));
        let table = design.table(&created.unwrap().created.unwrap()).unwrap();
        assert_eq!(table.name.name, "facturas");
        assert_eq!(table.primary_key(), Some(&["id".to_string()][..]));
        assert_eq!(table.columns[0].identity.is_some(), engine == Postgres);
        assert!(design.problems().is_empty());
    }
}

#[test]
fn dropping_a_table_takes_its_triggers_and_the_keys_that_point_to_it() {
    let mut design = design(Postgres);
    let applied = design.apply(&Edit::DropTable(id("clientes"))).unwrap();
    assert_eq!(
        applied.effects,
        ["«pedidos» pierde su clave foránea «pedidos_cliente_fkey» (cliente → clientes.id)"]
    );
    assert_eq!(design.current().tables[0].foreign_keys().count(), 0);
    let warning = &design.problems()[0];
    assert_eq!(warning.severity, Severity::Warning);
    assert!(warning.message.contains("resumen"), "{}", warning.message);

    let applied = design.apply(&Edit::DropTable(id("pedidos"))).unwrap();
    assert_eq!(applied.effects, ["Se elimina el trigger «avisar»"]);
}

/// `public.clientes_id_seq`, tied to `clientes.id` the way the engine writes it.
fn with_sequence() -> Design {
    let mut model = shop(Postgres);
    let object = |kind, name: &str, parent, definition: &str| OpaqueObject {
        id: id(name),
        kind,
        name: named(Postgres, name),
        parent,
        definition: Some(definition.to_string()),
    };
    let sequence = "clientes_id_seq";
    let tie = "ALTER SEQUENCE public.clientes_id_seq OWNED BY public.clientes.id";
    let owner = Some(named(Postgres, "clientes"));
    model.opaque.extend([
        object(OpaqueKind::Sequence, sequence, None, "CREATE SEQUENCE x"),
        object(OpaqueKind::Setting, "clientes_id_seq OWNED BY", owner, tie),
        object(OpaqueKind::Sequence, "suelta", None, "CREATE SEQUENCE y"),
    ]);
    Design::new(model)
}

#[test]
fn the_sequence_of_a_serial_goes_away_with_its_table_or_its_column() {
    let sequences = |design: &Design| -> Vec<String> {
        let opaque = design.current().opaque.iter();
        let found = opaque.filter(|o| o.name.name.contains("_seq") || o.name.name == "suelta");
        found.map(|o| o.name.name.clone()).collect()
    };
    for edit in [
        Edit::DropTable(id("clientes")),
        Edit::DropColumn(id("clientes/id")),
    ] {
        let mut design = with_sequence();
        design.apply(&edit).unwrap();
        assert_eq!(sequences(&design), ["suelta"], "{edit:?}");
        design.undo();
        assert_eq!(sequences(&design).len(), 3);
    }
    let mut design = with_sequence();
    let other = design.current().tables.iter();
    let other = other.flat_map(|t| &t.columns);
    let mut other = other.filter(|c| c.name != "id").map(|c| c.id.clone());
    let other = other.next_back().unwrap();
    design.apply(&Edit::DropColumn(other)).unwrap();
    assert_eq!(sequences(&design).len(), 3);
}

#[test]
fn dropping_a_column_takes_the_keys_and_indexes_that_use_it() {
    let mut design = design(Postgres);
    let applied = design
        .apply(&Edit::DropColumn(id("pedidos/cliente")))
        .unwrap();
    assert_eq!(applied.effects.len(), 2, "{:?}", applied.effects);
    let applied = design.apply(&Edit::DropColumn(id("clientes/id"))).unwrap();
    assert_eq!(applied.effects, ["Se elimina la clave primaria"]);
    assert!(design.problems().is_empty());
}

#[test]
fn the_other_end_loses_its_key_when_the_referenced_column_goes_away() {
    let mut design = design(Sqlite);
    let applied = design.apply(&Edit::DropColumn(id("clientes/id"))).unwrap();
    let effects = applied.effects.join("; ");
    assert!(
        effects.contains("«pedidos» pierde su clave foránea"),
        "{effects}"
    );
}

#[test]
fn renaming_follows_the_name_everywhere() {
    let mut design = design(Postgres);
    design
        .apply(&Edit::RenameColumn {
            column: id("pedidos/cliente"),
            name: "comprador".into(),
        })
        .unwrap();
    let table = design.table(&id("pedidos")).unwrap();
    assert_eq!(
        table.foreign_keys().next().unwrap().1.columns,
        ["comprador"]
    );
    assert_eq!(
        table.indexes[0].parts[0].key,
        IndexKey::Column("comprador".into())
    );
    assert!(design.problems().is_empty());
}

#[test]
fn a_foreign_key_is_named_and_checked() {
    let mut design = design(Postgres);
    let add = |from: &str, to: &str| Edit::AddForeignKey {
        table: id("pedidos"),
        columns: vec![id(from)],
        target: id("clientes"),
        referenced: vec![id(to)],
    };
    assert!(error(&mut design, add("pedidos/cliente", "clientes/id")).contains("ya existe"));
    let created = design.apply(&add("pedidos/total", "clientes/id")).unwrap();
    let table = design.table(&id("pedidos")).unwrap();
    let (key, _) = table.foreign_keys().last().unwrap();
    assert_eq!(Some(&key.id), created.created.as_ref());
    assert_eq!(key.name.as_deref(), Some("pedidos_total_fkey"));
    assert!(design.problems().is_empty());

    // Not unique, and an integer cannot be compared to a text.
    design
        .apply(&add("pedidos/total", "clientes/nombre"))
        .unwrap();
    let problems = design.problems();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems
        .iter()
        .any(|p| p.message.contains("tipos compatibles")));
}

#[test]
fn a_foreign_key_can_change_its_ends_and_what_it_does() {
    let mut design = design(Sqlite);
    design
        .apply(&Edit::SetForeignKey {
            constraint: id("pedidos!cliente_fkey"),
            columns: vec![id("pedidos/total")],
            target: id("clientes"),
            referenced: vec![id("clientes/id")],
            on_delete: ReferentialAction::Cascade,
            on_update: ReferentialAction::NoAction,
        })
        .unwrap();
    let table = design.table(&id("pedidos")).unwrap();
    let (_, key) = table.foreign_keys().next().unwrap();
    assert_eq!(key.columns, ["total"]);
    assert_eq!(key.on_delete, ReferentialAction::Cascade);
}

#[test]
fn changing_the_primary_key_keeps_the_rules_of_each_engine() {
    let mut design = design(Postgres);
    let set = |columns: &[&str]| Edit::SetPrimaryKey {
        table: id("clientes"),
        columns: columns.iter().map(|c| id(c)).collect(),
    };
    design
        .apply(&set(&["clientes/id", "clientes/correo"]))
        .unwrap();
    let table = design.table(&id("clientes")).unwrap();
    assert!(!table.column("correo").unwrap().nullable);
    let refused = Edit::SetNullable {
        column: id("clientes/correo"),
        nullable: true,
    };
    assert!(error(&mut design, refused).contains("clave primaria"));
    design.apply(&set(&[])).unwrap();
    assert_eq!(design.table(&id("clientes")).unwrap().primary_key(), None);
}

#[test]
fn types_and_defaults_are_checked_before_getting_into_the_sql() {
    let mut design = design(Postgres);
    let set_type = |native: &str| Edit::SetType {
        column: id("pedidos/total"),
        native: native.into(),
    };
    design.apply(&set_type("INT8")).unwrap();
    let column = design
        .table(&id("pedidos"))
        .unwrap()
        .column("total")
        .unwrap();
    assert_eq!(column.column_type.native, "bigint");
    assert_eq!(column.column_type.logical, LogicalType::BigInt);
    assert!(error(&mut design, set_type("text); DROP TABLE x")).contains("no es válido"));
    assert!(error(&mut design, set_type("bigserial")).contains("serial"));
    assert!(error(&mut design, set_type(" ")).contains("Falta el tipo"));
    let default = |text: &str| Edit::SetDefault {
        column: id("pedidos/total"),
        default: Some(text.into()),
    };
    design.apply(&default(" 0 ")).unwrap();
    assert!(error(&mut design, default("0; DELETE FROM x")).contains("no es válido"));
    design.apply(&default("")).unwrap();
    let column = design
        .table(&id("pedidos"))
        .unwrap()
        .column("total")
        .unwrap();
    assert_eq!(column.default, None);
}

#[test]
fn what_is_kept_as_text_is_read_only_and_says_why() {
    let mut design = design(Sqlite);
    let message = error(&mut design, Edit::DropTable(id("opaque:busqueda")));
    assert!(message.contains("solo lectura"), "{message}");
    let gone = error(&mut design, Edit::DropTable(id("nada")));
    assert!(gone.contains("ya no está"));
}

#[test]
fn a_constraint_with_unknown_options_can_only_be_renamed_or_dropped() {
    let mut model = shop(Postgres);
    let native = "FOREIGN KEY (cliente) REFERENCES clientes(id) DEFERRABLE";
    model.tables[1].constraints[1].native = Some(native.into());
    let mut design = Design::new(model);
    let set = Edit::SetForeignKey {
        constraint: id("pedidos!cliente_fkey"),
        columns: vec![id("pedidos/total")],
        target: id("clientes"),
        referenced: vec![id("clientes/id")],
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    };
    assert!(error(&mut design, set).contains("DEFERRABLE"));
    design
        .apply(&Edit::RenameConstraint {
            constraint: id("pedidos!cliente_fkey"),
            name: "otro".into(),
        })
        .unwrap();
    let drop = Edit::DropConstraint(id("pedidos!cliente_fkey"));
    design.apply(&drop).unwrap();
}

#[test]
fn enums_are_renamed_where_they_are_used_and_not_dropped_until_nobody_does() {
    let mut design = design(Postgres);
    let created = design.apply(&Edit::CreateEnum {
        name: named(Postgres, "estado"),
        values: vec!["nuevo".into(), "pagado".into()],
    });
    let enum_id = created.unwrap().created.unwrap();
    let set = Edit::SetType {
        column: id("pedidos/total"),
        native: "public.estado".into(),
    };
    design.apply(&set).unwrap();
    let default = Edit::SetDefault {
        column: id("pedidos/total"),
        default: Some("'nuevo'::public.estado".into()),
    };
    design.apply(&default).unwrap();
    design
        .apply(&Edit::RenameEnum {
            enum_type: enum_id.clone(),
            name: "Fase".into(),
        })
        .unwrap();
    let column = design
        .table(&id("pedidos"))
        .unwrap()
        .column("total")
        .unwrap();
    assert_eq!(column.column_type.native, "public.\"Fase\"");
    assert_eq!(column.column_type.logical, LogicalType::Enum);
    assert_eq!(column.default.as_deref(), Some("'nuevo'::public.\"Fase\""));
    let message = error(&mut design, Edit::DropEnum(enum_id.clone()));
    assert!(message.contains("pedidos.total"), "{message}");
    let repeated = Edit::SetEnumValues {
        enum_type: enum_id,
        values: vec!["a".into(), "a".into()],
    };
    assert!(error(&mut design, repeated).contains("repetido"));
    let mut lite = common::design(Sqlite);
    let create = Edit::CreateEnum {
        name: named(Sqlite, "estado"),
        values: vec![],
    };
    assert!(error(&mut lite, create).contains("SQLite no tiene"));
}

#[test]
fn indexes_get_a_free_name() {
    let mut design = design(Postgres);
    let add = Edit::AddIndex {
        table: id("pedidos"),
        columns: vec![id("pedidos/total")],
        unique: true,
    };
    design.apply(&add).unwrap();
    let second = design.apply(&add).unwrap().created.unwrap();
    let table = design.table(&id("pedidos")).unwrap();
    let names: Vec<&str> = table.indexes.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "pedidos_cliente",
            "pedidos_total_idx",
            "pedidos_total_idx_2"
        ]
    );
    let set = Edit::SetIndex {
        index: second,
        columns: vec![(id("pedidos/id"), true), (id("pedidos/total"), false)],
        unique: false,
    };
    design.apply(&set).unwrap();
    assert!(design.table(&id("pedidos")).unwrap().indexes[2].parts[0].descending);
}

#[test]
fn problems_that_were_already_there_are_not_blamed_on_the_design() {
    let mut model = shop(Sqlite);
    model.tables[0].constraints.remove(0);
    let mut design = Design::new(model);
    assert!(design.problems().is_empty());
    let rename = Edit::RenameColumn {
        column: id("clientes/nombre"),
        name: "CORREO".into(),
    };
    design.apply(&rename).unwrap();
    assert_eq!(design.problems().len(), 1);
}
