mod common;

use common::*;
use dbcraft_core::domain::schema::QualifiedName;
use dbcraft_core::EngineKind::{Postgres, Sqlite};
use dbcraft_design::{Edit, Status};

fn rename(column: &str, name: &str) -> Edit {
    Edit::RenameColumn {
        column: id(column),
        name: name.into(),
    }
}

#[test]
fn every_step_can_be_undone_and_done_again() {
    for engine in [Postgres, Sqlite] {
        let mut design = design(engine);
        let edits = [
            Edit::CreateTable(QualifiedName::new(schema(engine), "facturas")),
            rename("clientes/correo", "email"),
            Edit::DropColumn(id("pedidos/cliente")),
            Edit::DropTable(id("clientes")),
            Edit::RenameTable {
                table: id("pedidos"),
                name: "compras".into(),
            },
        ];
        let mut seen = vec![design.current().clone()];
        for edit in &edits {
            design.apply(edit).unwrap();
            seen.push(design.current().clone());
        }
        for expected in seen.iter().rev().skip(1) {
            assert!(design.undo());
            assert_eq!(design.current(), expected);
        }
        assert!(!design.undo() && !design.has_changes());
        for expected in &seen[1..] {
            assert!(design.redo());
            assert_eq!(design.current(), expected);
        }
        assert!(!design.redo());
    }
}

#[test]
fn something_new_after_undoing_forgets_what_was_undone() {
    let mut design = design(Sqlite);
    design.apply(&rename("clientes/correo", "a")).unwrap();
    design.undo();
    assert_eq!(design.redo_label(), Some("renombrar la columna"));
    design.apply(&rename("clientes/correo", "b")).unwrap();
    assert!(!design.redo());
    assert_eq!(design.undo_label(), Some("renombrar la columna"));
}

#[test]
fn an_edit_that_changes_nothing_is_not_a_step() {
    let mut design = design(Sqlite);
    design
        .apply(&rename("clientes/correo", " correo "))
        .unwrap();
    assert_eq!(design.undo_label(), None);
    assert_eq!(design.revision(), 0);
}

#[test]
fn a_refused_edit_leaves_the_design_as_it_was() {
    let mut design = design(Sqlite);
    let before = design.current().clone();
    assert!(design.apply(&rename("clientes/correo", "  ")).is_err());
    assert!(design.apply(&rename("clientes/nada", "x")).is_err());
    assert_eq!(design.current(), &before);
    assert_eq!(design.undo_label(), None);
}

#[test]
fn each_object_knows_how_it_is_compared_to_the_database() {
    let mut design = design(Postgres);
    let applied = design.apply(&Edit::AddColumn {
        table: id("clientes"),
        name: "alta".into(),
        native: "date".into(),
    });
    let new = applied.unwrap().created.unwrap();
    design.apply(&rename("clientes/correo", "email")).unwrap();
    design
        .apply(&Edit::DropColumn(id("clientes/nombre")))
        .unwrap();
    assert_eq!(design.status(&new), Some(Status::New));
    assert_eq!(design.status(&id("clientes/correo")), Some(Status::Changed));
    assert_eq!(design.status(&id("clientes/nombre")), Some(Status::Removed));
    assert_eq!(design.status(&id("clientes/id")), None);
    assert_eq!(design.status(&id("clientes")), Some(Status::Changed));
    assert_eq!(design.status(&id("pedidos")), None);

    // Doing the opposite by hand leaves nothing to apply either.
    design.undo();
    design.apply(&rename("clientes/correo", "correo")).unwrap();
    design.apply(&Edit::DropColumn(new)).unwrap();
    assert!(!design.has_changes());
}

#[test]
fn what_is_removed_can_still_be_drawn_in_its_place() {
    let mut design = design(Postgres);
    design
        .apply(&Edit::RenameTable {
            table: id("clientes"),
            name: "personas".into(),
        })
        .unwrap();
    design.apply(&rename("clientes/id", "clave")).unwrap();
    design
        .apply(&Edit::DropColumn(id("clientes/correo")))
        .unwrap();
    design.apply(&Edit::DropTable(id("pedidos"))).unwrap();

    let merged = design.with_removed();
    let names = |i: usize| -> Vec<&str> {
        let columns = merged.tables[i].columns.iter();
        columns.map(|c| c.name.as_str()).collect()
    };
    assert_eq!(names(0), ["clave", "correo", "nombre"]);
    assert_eq!(names(1), ["id", "cliente", "total"]);
    // The line that goes away still knows where it went, with the new names.
    let (_, key) = merged.tables[1].foreign_keys().next().unwrap();
    assert_eq!(key.referenced_table.name, "personas");
    assert_eq!(key.referenced_columns, ["clave"]);
    assert_eq!(design.status(&id("pedidos!cliente_fkey")), None);
    assert_eq!(design.status(&id("pedidos")), Some(Status::Removed));
}
