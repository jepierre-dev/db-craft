use std::sync::mpsc;
use std::sync::Arc;

use dbcraft_core::domain::schema::{
    Column, ColumnType, Constraint, ConstraintKind, LogicalType, SchemaModel,
};

use super::*;

fn column(table: &str, name: &str) -> Column {
    Column {
        id: ObjectId::from_name(&format!("{table}/{name}")),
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

pub fn table(name: &str, columns: &[&str]) -> Table {
    Table {
        id: ObjectId::from_name(name),
        name: QualifiedName::new("main", name),
        columns: columns.iter().map(|c| column(name, c)).collect(),
        constraints: vec![Constraint {
            id: ObjectId::from_name(&format!("{name}!pk")),
            name: None,
            kind: ConstraintKind::PrimaryKey {
                columns: vec!["id".into()],
            },
            native: None,
        }],
        indexes: Vec::new(),
        options: Vec::new(),
        comment: None,
    }
}

pub struct Session {
    pub state: DiagramState,
    done: mpsc::Receiver<()>,
}

impl Session {
    pub fn new() -> Self {
        let (sender, done) = mpsc::channel();
        let wake = Arc::new(move || {
            let _ = sender.send(());
        });
        let mut state = DiagramState::new("tienda", DiagramView::All, wake);
        let model = SchemaModel {
            tables: vec![
                table("clientes", &["id", "nombre"]),
                table("pedidos", &["id", "cliente"]),
            ],
            ..SchemaModel::empty(EngineKind::Sqlite)
        };
        state.receive(DiagramSource::from_model(model));
        state.draw(Vec::new(), true);
        let mut this = Self { state, done };
        this.settle();
        this.state.start_editing();
        this
    }

    pub fn settle(&mut self) {
        while self.state.is_arranging() {
            self.done.recv().unwrap();
            self.state.poll();
        }
    }

    fn marks(&self) -> Vec<(String, Mark)> {
        let tables = &self.state.scene.as_ref().unwrap().graph().tables;
        tables.iter().map(|t| (t.name.clone(), t.mark)).collect()
    }
}

#[test]
fn a_new_table_appears_where_it_was_asked_for_ready_to_be_named() {
    let mut session = Session::new();
    let corner = Point::new(4_000.0, 4_000.0);
    session.state.create_table(corner);
    session.settle();
    let selected = session.state.selected.unwrap();
    let scene = session.state.scene.as_ref().unwrap();
    assert_eq!(scene.table_rects()[selected].min, corner);
    assert_eq!(scene.graph().tables[selected].name, "tabla_nueva");
    let id = session.state.drawn_table(selected).unwrap().id.clone();
    let editing = session.state.editing.as_mut().unwrap();
    assert_eq!(editing.focus, Some(Field::TableName(id.clone())));

    editing.draft = Some(super::super::Draft {
        field: Field::TableName(id),
        text: "facturas".into(),
    });
    session.state.finish_draft();
    session.settle();
    assert!(session.marks().contains(&("facturas".into(), Mark::New)));
    assert_eq!(session.state.selected, Some(selected));
}

#[test]
fn what_is_dropped_stays_in_view_until_it_is_applied_and_leaving_brings_it_back() {
    let mut session = Session::new();
    session
        .state
        .edit(&Edit::DropTable(ObjectId::from_name("clientes")));
    session.settle();
    let expected = [
        ("pedidos".to_string(), Mark::Same),
        ("clientes".to_string(), Mark::Removed),
    ];
    assert_eq!(session.marks(), expected);
    assert!(session.state.is_removed(1) && session.state.has_unapplied_changes());
    session.state.stop_editing();
    session.settle();
    assert!(session.marks().iter().all(|(_, mark)| *mark == Mark::Same));
    assert!(session.state.editing.is_none());
}

#[test]
fn a_key_dragged_from_either_end_goes_in_the_table_that_references() {
    for (from, to) in [((1, 1), (0, 0)), ((0, 0), (1, 1))] {
        let mut session = Session::new();
        session.state.link(from, to);
        session.settle();
        let table = session.state.drawn_table(1).unwrap();
        let (_, key) = table.foreign_keys().next().unwrap();
        assert_eq!(key.columns, ["cliente"]);
        assert_eq!(key.referenced_table.name, "clientes");
        let relation = &session.state.scene.as_ref().unwrap().graph().relations[0];
        assert_eq!((relation.source, relation.mark), (1, Mark::New));
    }
}

#[test]
fn a_refused_edit_says_why_and_the_next_one_clears_it() {
    let mut session = Session::new();
    let id = ObjectId::from_name("clientes/nombre");
    let rename = |name: &str| Edit::RenameColumn {
        column: id.clone(),
        name: name.into(),
    };
    session.state.edit(&rename(" "));
    let editing = session.state.editing.as_ref().unwrap();
    assert!(editing.notice.as_ref().unwrap().is_error);
    session.state.edit(&rename("id"));
    let editing = session.state.editing.as_ref().unwrap();
    assert_eq!(editing.notice, None);
    assert_eq!((editing.errors(), editing.problems.len()), (1, 1));
    session.state.undo();
    assert_eq!(session.state.editing.as_ref().unwrap().errors(), 0);
}

#[test]
fn the_plan_is_made_apart_and_forgotten_when_something_changes() {
    let mut session = Session::new();
    let drop = Edit::DropColumn(ObjectId::from_name("clientes/nombre"));
    session.state.edit(&drop);
    session.settle();
    session.state.start_review();
    let review = |s: &mut DiagramState| {
        let editing = s.editing.as_mut().unwrap();
        editing.review.take()
    };
    let mut ready = review(&mut session.state).unwrap();
    while ready.migration.is_none() {
        assert_eq!(ready.error, None);
        std::thread::sleep(std::time::Duration::from_millis(1));
        ready.poll();
    }
    assert_eq!(ready.unaccepted(), 1);
    let object = ready.plan().unwrap().destructive[0].object.clone();
    ready.accepted.insert(object);
    assert_eq!(ready.unaccepted(), 0);

    session.state.start_review();
    session.state.undo();
    assert!(review(&mut session.state).is_none());
}
