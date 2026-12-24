use dbcraft_core::domain::schema::{DataProblem, MigrationReport, ObjectId, Table};
use dbcraft_design::Edit;
use dbcraft_diagram::Point;
use dbcraft_schema::Differences;

use super::super::design::tests::{table, Session};
use super::*;

fn design(session: &Session) -> &Design {
    &session.state.editing.as_ref().unwrap().design
}

fn names(design: &Design) -> Vec<String> {
    let tables = design.current().tables.iter();
    tables.map(|t| t.name.name.clone()).collect()
}

fn failed(reason: &str, state: &str) -> MigrationError {
    MigrationError::Failed {
        step: None,
        reason: reason.into(),
        state: state.into(),
        backups: Vec::new(),
    }
}

fn done(schema: Option<SchemaModel>) -> MigrationResult {
    MigrationResult {
        report: MigrationReport {
            backups: vec!["C:/copia.sqlite".into()],
            notes: Vec::new(),
        },
        schema,
        differences: Differences::default(),
    }
}

/// What the database says after the changes: the new tables have an identity of its own.
fn read_back(design: &Design) -> SchemaModel {
    let mut model = design.current().clone();
    for table in &mut model.tables {
        table.id = ObjectId::from_name(&table.name.name);
    }
    model
}

fn with_base(session: &Session, change: impl FnOnce(&mut Vec<Table>)) -> DiagramSource {
    let mut model = design(session).base().clone();
    change(&mut model.tables);
    DiagramSource::from_model(model)
}

#[test]
fn a_failure_asks_to_read_again_only_if_the_database_may_be_different() {
    let nothing = Failure::new(failed("se cayó", "No se cambió nada"), &[]);
    assert!(!nothing.is_stale && nothing.hint.is_none());
    assert_eq!(nothing.state, "No se cambió nada.");
    let half = Failure::new(failed("se cayó", "Quedó hecho el paso 1"), &[]);
    assert!(half.is_stale);
    assert_eq!(half.title, "El cambio falló");
    let unknown = failed("se cayó", MigrationError::NO_ANSWER);
    assert!(unknown.is_uncertain());
    let unknown = Failure::new(unknown, &[]);
    assert!(unknown.is_stale, "the plan may be done already");
    assert_eq!(unknown.title, "No se sabe si el cambio se aplicó");
    let conflict = Failure::new(MigrationError::Conflict(vec!["«a» cambió".into()]), &[]);
    assert!(conflict.is_stale);
    assert_eq!(conflict.reasons, ["«a» cambió"]);
}

#[test]
fn a_database_in_use_names_the_console_that_may_be_in_the_way() {
    let busy = || {
        let reason = "Otro programa está usando la base y no la soltó a tiempo";
        failed(reason, "No se cambió nada")
    };
    let hint = |consoles: &[(String, Hold)]| Failure::new(busy(), consoles).hint.unwrap();
    let one = hint(&[("Consola 2".into(), Hold::Transaction)]);
    assert!(one.contains("«Consola 2» tiene una transacción"), "{one}");
    let many = hint(&[
        ("Consola 1".into(), Hold::Read),
        ("Consola 3".into(), Hold::Query),
    ]);
    assert!(many.contains("«Consola 1» tiene filas sin leer"), "{many}");
    assert!(many.contains("«Consola 3» está ejecutando"), "{many}");
    assert!(hint(&[]).contains("otro programa"));
}

#[test]
fn each_data_problem_is_a_reason() {
    let problem = |message: &str| DataProblem {
        object: ObjectId::from_name("x"),
        message: message.into(),
        rows: 3,
    };
    let error = MigrationError::Data(vec![problem("hay 3 nulos"), problem("hay repetidos")]);
    let failure = Failure::new(error, &[]);
    assert_eq!(failure.reasons, ["Hay 3 nulos", "Hay repetidos"]);
}

#[test]
fn what_was_applied_is_the_new_start_and_a_new_table_keeps_its_place() {
    let mut session = Session::new();
    let corner = Point::new(4_000.0, 4_000.0);
    session.state.create_table(corner);
    session.settle();
    let schema = read_back(design(&session));
    let moved = session.state.applied(done(Some(schema)), 1);
    session.settle();

    let places: Vec<_> = moved
        .iter()
        .map(|k| (k.key.name.as_str(), k.rect.min))
        .collect();
    assert_eq!(places, [("tabla_nueva", corner)]);
    assert!(!moved[0].key.is_new());
    assert!(!design(&session).has_changes());
    let editing = session.state.editing.as_ref().unwrap();
    let outcome = editing.outcome.as_ref().unwrap();
    assert_eq!(outcome.backups, ["C:/copia.sqlite"]);
    let state = &session.state;
    let at = state.keys.iter().position(|k| k.name == "tabla_nueva");
    let scene = state.scene.as_ref().unwrap();
    assert_eq!(scene.table_rects()[at.unwrap()].min, corner);
}

#[test]
fn an_applied_design_that_cannot_be_read_back_is_still_applied() {
    let mut session = Session::new();
    session.state.create_table(Point::new(4_000.0, 0.0));
    session.settle();
    session.state.applied(done(None), 1);
    assert!(!session.state.has_unapplied_changes());
    assert_eq!(names(design(&session)).len(), 3);
}

#[test]
fn changes_stay_over_what_others_did_in_the_meantime() {
    let mut session = Session::new();
    let rename = Edit::RenameTable {
        table: ObjectId::from_name("clientes"),
        name: "personas".into(),
    };
    session.state.edit(&rename);
    session.settle();
    session.state.keeps_changes = true;
    let source = with_base(&session, |tables| tables.push(table("facturas", &["id"])));
    assert!(session.state.rebase(source).is_some());
    let design = design(&session);
    assert!(design.has_changes());
    let names = names(design);
    assert!(names.contains(&"personas".into()) && names.contains(&"facturas".into()));
    assert!(!session.state.keeps_changes);
}

#[test]
fn a_conflict_leaves_the_design_alone_and_says_why() {
    let mut session = Session::new();
    let rename = Edit::RenameTable {
        table: ObjectId::from_name("clientes"),
        name: "personas".into(),
    };
    session.state.edit(&rename);
    session.settle();
    session.state.keeps_changes = true;
    let source = with_base(&session, |tables| tables[0].name.name = "socios".into());
    assert!(session.state.rebase(source).is_none());
    let prompt = session.state.refresh_prompt.as_ref().unwrap();
    assert!(!prompt.conflicts.is_empty());
    assert!(names(design(&session)).contains(&"personas".into()));
}
