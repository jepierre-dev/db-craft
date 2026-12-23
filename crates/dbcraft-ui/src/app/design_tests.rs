use std::time::{Duration, Instant};

use dbcraft_core::domain::schema::{
    Column, ColumnType, LogicalType, MigrationError, ObjectId, QualifiedName, SchemaModel, Table,
};
use dbcraft_core::TxState;
use dbcraft_design::Edit;

use super::super::diagrams::tests::{answer, app, arranged};
use super::*;
use crate::runtime::DesignEvent;
use crate::state::{DiagramSource, Review};

fn column(name: &str) -> Column {
    Column {
        id: ObjectId::from_name(&format!("notas/{name}")),
        name: name.into(),
        column_type: ColumnType {
            logical: LogicalType::BigInt,
            native: "INTEGER".into(),
        },
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        collation: None,
        extra: None,
        comment: None,
    }
}

fn database() -> DiagramSource {
    DiagramSource::from_model(SchemaModel {
        tables: vec![Table {
            id: ObjectId::from_name("notas"),
            name: QualifiedName::new("main", "notas"),
            columns: vec![column("id"), column("texto")],
            constraints: Vec::new(),
            indexes: Vec::new(),
            options: Vec::new(),
            comment: None,
        }],
        ..SchemaModel::empty(dbcraft_core::EngineKind::Sqlite)
    })
}

/// The app with a design that drops a column, and that is a loss.
fn designing() -> (DbCraftApp, egui::Context) {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    arranged(&mut app);
    app.start_design();
    let drop = Edit::DropColumn(ObjectId::from_name("notas/texto"));
    app.diagram.as_mut().unwrap().edit(&drop).unwrap();
    arranged(&mut app);
    (app, ctx)
}

fn review(app: &mut DbCraftApp) -> &mut Review {
    let editing = app.diagram.as_mut().unwrap().editing.as_mut().unwrap();
    editing.review.as_mut().unwrap()
}

fn reviewing() -> (DbCraftApp, egui::Context) {
    let (mut app, ctx) = designing();
    app.diagram.as_mut().unwrap().start_review();
    let start = Instant::now();
    while review(&mut app).migration.is_none() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(1));
        review(&mut app).poll();
    }
    (app, ctx)
}

fn accept_all(app: &mut DbCraftApp) {
    let review = review(app);
    let losses = &review.migration.as_ref().unwrap().plan.destructive;
    review.accepted = losses.iter().map(|l| l.object.clone()).collect();
}

fn applying(app: &DbCraftApp) -> Option<u64> {
    let editing = app.diagram.as_ref()?.editing.as_ref()?;
    editing.applying.as_ref().map(|a| a.work_id)
}

fn end(app: &mut DbCraftApp, work_id: u64, error: MigrationError) {
    let result = Box::new(Err(error));
    app.finish_design_work(DesignEvent::Applied { work_id, result });
}

#[test]
fn nothing_is_applied_until_every_loss_is_accepted() {
    let (mut app, _) = reviewing();
    app.apply_design();
    assert_eq!(applying(&app), None);
    accept_all(&mut app);
    app.apply_design();
    assert!(applying(&app).is_some());
}

#[test]
fn production_and_read_only_connections_only_get_the_script() {
    let (mut app, _) = reviewing();
    accept_all(&mut app);
    let config = &mut app.active_connection.as_mut().unwrap().config;
    config.color_tag = Some("prod".into());
    assert!(app.migration_target().refusal.is_some());
    app.apply_design();
    assert_eq!(applying(&app), None);

    let config = &mut app.active_connection.as_mut().unwrap().config;
    config.color_tag = None;
    config.read_only = true;
    app.apply_design();
    assert_eq!(applying(&app), None);
}

#[test]
fn losses_are_counted_once_and_a_late_answer_is_ignored() {
    let (mut app, _) = reviewing();
    app.follow_review();
    let work_id = review(&mut app).counting.unwrap();
    app.follow_review();
    assert_eq!(review(&mut app).counting, Some(work_id));
    let loss = review(&mut app).plan().unwrap().destructive[0].clone();
    assert_eq!(review(&mut app).count_text(&loss), "contando...");
    let answer = |work_id, count| DesignEvent::Counted {
        work_id,
        object: loss.object.clone(),
        count,
    };
    app.finish_design_work(answer(work_id + 100, Some(7)));
    assert_eq!(review(&mut app).count_text(&loss), "contando...");
    app.finish_design_work(answer(work_id, Some(1_120)));
    assert_eq!(review(&mut app).count_text(&loss), "1.120 valores no nulos");
    app.follow_review();
    assert_eq!(review(&mut app).counting, None);
}

#[test]
fn what_could_not_be_counted_is_never_a_zero() {
    let (mut app, _) = reviewing();
    app.follow_review();
    let work_id = review(&mut app).counting.unwrap();
    let loss = review(&mut app).plan().unwrap().destructive[0].clone();
    app.finish_design_work(DesignEvent::Counted {
        work_id,
        object: loss.object.clone(),
        count: None,
    });
    assert_eq!(review(&mut app).count_text(&loss), "no se pudo contar");
}

#[test]
fn another_change_makes_a_new_plan_with_nothing_accepted() {
    let (mut app, _) = reviewing();
    accept_all(&mut app);
    app.close_review();
    let diagram = app.diagram.as_mut().unwrap();
    diagram.start_review();
    assert!(review(&mut app).accepted.is_empty());
}

#[test]
fn the_design_cannot_change_while_it_is_being_applied() {
    let (mut app, _) = reviewing();
    accept_all(&mut app);
    app.apply_design();
    let diagram = app.diagram.as_mut().unwrap();
    diagram.undo();
    let drop = Edit::DropTable(ObjectId::from_name("notas"));
    assert!(diagram.edit(&drop).is_none());
    assert!(diagram.has_unapplied_changes());
    app.refresh_diagram();
    let diagram = app.diagram.as_ref().unwrap();
    assert!(diagram.refresh_prompt.is_none() && diagram.reading.is_none());
}

#[test]
fn a_failure_keeps_the_design_and_names_the_console_in_the_way() {
    let (mut app, _) = reviewing();
    accept_all(&mut app);
    app.apply_design();
    let work_id = applying(&app).unwrap();
    app.tabs[0].tx_state = TxState::InTransaction;
    let title = app.tabs[0].title.clone();
    let error = || MigrationError::Failed {
        step: None,
        reason: "Otro programa está usando la base y no la soltó a tiempo".into(),
        state: "No se cambió nada".into(),
        backups: Vec::new(),
    };
    // The end of some other work says nothing about this one.
    end(&mut app, work_id + 100, error());
    assert_eq!(applying(&app), Some(work_id));
    end(&mut app, work_id, error());
    assert_eq!(applying(&app), None);
    let failure = review(&mut app).failure.clone().unwrap();
    assert!(failure.hint.unwrap().contains(&title));
    // It can be tried again with the same plan.
    assert!(review(&mut app).ready_to_apply().is_some());
}

#[test]
fn a_plan_for_a_database_that_changed_cannot_be_tried_again() {
    let (mut app, _) = reviewing();
    accept_all(&mut app);
    app.apply_design();
    let work_id = applying(&app).unwrap();
    let error = MigrationError::Conflict(vec!["«notas» cambió".into()]);
    end(&mut app, work_id, error);
    app.apply_design();
    assert_eq!(applying(&app), None);
    app.refresh_keeping_changes();
    assert!(app.diagram.as_ref().unwrap().reading.is_some());
}

#[test]
fn leaving_asks_first_and_cancelling_keeps_everything() {
    let (mut app, ctx) = designing();
    app.request_close_diagram(&ctx);
    let question = app.confirmation.take().unwrap();
    assert!(question.reasons[0].contains("sin aplicar"));
    assert!(app.offers_script(&question.action));
    assert!(app.diagram.as_ref().unwrap().has_unapplied_changes());
    app.request_diagram(&ctx, None);
    assert!(app.confirmation.take().is_some());
    app.run_confirmed(question.action, &ctx);
    assert!(app.diagram.is_none());
}

#[test]
fn without_changes_there_is_nothing_to_ask() {
    let (mut app, ctx) = designing();
    app.diagram.as_mut().unwrap().undo();
    app.request_close_diagram(&ctx);
    assert!(app.confirmation.is_none() && app.diagram.is_none());
}

#[test]
fn a_script_saved_after_giving_up_does_not_leave_anyway() {
    let (mut app, ctx) = designing();
    app.request_close_diagram(&ctx);
    app.save_design_script(std::env::temp_dir().join("no-existe").join("x.sql"));
    assert_eq!(app.diagram.as_ref().unwrap().script, ScriptCopy::Saving);
    app.forget_script();
    app.finish_design_work(DesignEvent::ScriptSaved(Ok("x.sql".into())));
    assert_eq!(app.diagram.as_ref().unwrap().script, ScriptCopy::NotAsked);
}

#[test]
fn refreshing_asks_what_to_do_with_the_changes() {
    let (mut app, _) = designing();
    app.refresh_diagram();
    assert!(app.diagram.as_ref().unwrap().refresh_prompt.is_some());
    assert!(app.diagram.as_ref().unwrap().reading.is_none());
    app.refresh_keeping_changes();
    answer(&mut app, 1, database());
    assert!(arranged(&mut app).has_unapplied_changes());
    app.refresh_without_changes();
    answer(&mut app, 1, database());
    assert!(!arranged(&mut app).has_unapplied_changes());
}
