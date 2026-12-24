//! Editing the database on its diagram.

use std::sync::Arc;

use dbcraft_core::domain::schema::{Column, MigrationOptions, ObjectId, QualifiedName, Table};
use dbcraft_core::EngineKind;
use dbcraft_design::{free_name, Applied, Edit};
use dbcraft_diagram::{Mark, Point};

use super::{DiagramSource, DiagramState, DiagramView, Editing, Field, Review, TableKey};

impl DiagramState {
    /// The example has nothing behind it to edit.
    pub fn can_edit(&self) -> bool {
        let model = self.source.as_ref().and_then(|s| s.model.as_ref());
        self.scene.is_some() && model.is_some()
    }

    pub fn start_editing(&mut self) {
        let model = self.source.as_ref().and_then(|s| s.model.as_ref());
        if let (None, Some(model)) = (&self.editing, model) {
            self.editing = Some(Box::new(Editing::new(model.as_ref().clone())));
            // The panel takes a part of the canvas: whoever was seeing it all still should.
            let bounds = self.scene.as_ref().map(|s| s.bounds());
            let view = self.camera.visible(self.canvas);
            self.fit_pending |= bounds.is_some_and(|b| view.union(&b) == view);
        }
    }

    /// Goes back to the database as it is, without any of the changes.
    pub fn stop_editing(&mut self) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        if editing.design.has_changes() {
            let base = editing.design.base().clone();
            self.source = Some(Arc::new(DiagramSource::from_model(base)));
            self.draw_in_place();
        }
    }

    pub fn has_unapplied_changes(&self) -> bool {
        let editing = self.editing.as_ref();
        editing.is_some_and(|e| e.design.has_changes())
    }

    pub fn is_applying(&self) -> bool {
        let editing = self.editing.as_ref();
        editing.is_some_and(|e| e.applying.is_some())
    }

    pub fn edit(&mut self, edit: &Edit) -> Option<Applied> {
        self.edit_at(edit, None)
    }

    fn edit_at(&mut self, edit: &Edit, corner: Option<Point>) -> Option<Applied> {
        let editing = self.editing.as_mut().filter(|e| e.applying.is_none())?;
        let before = editing.design.revision();
        let applied = editing.apply(edit)?;
        if editing.design.revision() != before {
            let created = applied.created.as_ref();
            let wanted = created.zip(corner).map(|(id, corner)| {
                let key = TableKey {
                    id: id.as_str().to_string(),
                    ..TableKey::default()
                };
                (key, corner)
            });
            self.show_design(wanted.into_iter().collect());
        }
        Some(applied)
    }

    /// Writes down what was being typed. The fields call it as soon as they lose the keyboard.
    pub fn finish_draft(&mut self) {
        let editing = self.editing.as_mut();
        if let Some(draft) = editing.and_then(|e| e.draft.take()) {
            self.edit(&draft.into_edit());
        }
    }

    pub fn undo(&mut self) {
        self.step(Editing::undo);
    }

    pub fn redo(&mut self) {
        self.step(Editing::redo);
    }

    fn step(&mut self, step: impl Fn(&mut Editing)) {
        if let Some(editing) = self.editing.as_mut().filter(|e| e.applying.is_none()) {
            step(editing);
            self.show_design(Vec::new());
        }
    }

    fn show_design(&mut self, wanted: Vec<(TableKey, Point)>) {
        if let Some(editing) = &self.editing {
            self.source = Some(Arc::new(DiagramSource::from_design(&editing.design)));
            self.draw_with_new(wanted);
        }
    }

    /// Prepares the plan. It takes what is being typed into account.
    pub fn start_review(&mut self) {
        self.finish_draft();
        let wake = self.wake.clone();
        if let Some(editing) = &mut self.editing {
            let (base, current) = (editing.design.base(), editing.design.current());
            let options = self.plan_options.clone();
            editing.review = Some(Review::start(base.clone(), current.clone(), options, wake));
        }
    }

    /// How the plan is made: the one in review, or the next one.
    pub fn options_of_plan(&self) -> &MigrationOptions {
        let review = self.editing.as_ref().and_then(|e| e.review.as_ref());
        let plan = review.and_then(|r| r.plan());
        plan.map_or(&self.plan_options, |plan| &plan.options)
    }

    /// Adds a table with a corner at that point of the diagram, and lets the user name it.
    pub fn create_table(&mut self, corner: Point) {
        self.finish_draft();
        let Some(editing) = &self.editing else {
            return;
        };
        let model = editing.design.current();
        let schema = self.schema_for_new();
        let is_taken = |name: &str| {
            let mut tables = model.tables.iter();
            tables.any(|t| t.name.schema == schema && t.name.name.eq_ignore_ascii_case(name))
        };
        let name = QualifiedName::new(schema.clone(), free_name("tabla_nueva", is_taken));
        let applied = self.edit_at(&Edit::CreateTable(name), Some(corner));
        if let Some(id) = applied.and_then(|a| a.created) {
            self.select_when_drawn = Some(id.clone());
            self.focus_field(Field::TableName(id));
        }
    }

    pub fn add_column(&mut self, table: &ObjectId) {
        self.finish_draft();
        let Some(editing) = &self.editing else {
            return;
        };
        let Some(owner) = editing.design.table(table) else {
            return;
        };
        let is_taken = |name: &str| {
            let mut columns = owner.columns.iter();
            columns.any(|c| c.name.eq_ignore_ascii_case(name))
        };
        let edit = Edit::AddColumn {
            table: table.clone(),
            name: free_name("columna", is_taken),
            native: match editing.design.current().engine {
                EngineKind::Postgres => "text".to_string(),
                EngineKind::Sqlite => "TEXT".to_string(),
            },
        };
        if let Some(id) = self.edit(&edit).and_then(|a| a.created) {
            self.focus_field(Field::ColumnName(id));
        }
    }

    pub fn focus_field(&mut self, field: Field) {
        if let Some(editing) = &mut self.editing {
            if let Field::ColumnName(id) = &field {
                editing.column = Some(id.clone());
            }
            editing.focus = Some(field);
        }
    }

    /// The one in view, or the one of the table selected.
    fn schema_for_new(&self) -> String {
        if let DiagramView::Schema(schema) = &self.view {
            return schema.clone();
        }
        let near = self.selected.or(self.focus).and_then(|i| self.key(i));
        if let Some(key) = near {
            return key.schema.clone();
        }
        let schemas = self.source.as_ref().map_or(&[][..], |s| &s.schemas);
        let usual = schemas.iter().find(|(s, _)| s == "public" || s == "main");
        let any = usual.or(schemas.first());
        any.map_or_else(|| self.usual_schema().to_string(), |(s, _)| s.clone())
    }

    fn usual_schema(&self) -> &'static str {
        let editing = self.editing.as_ref();
        match editing.map(|e| e.design.current().engine) {
            Some(EngineKind::Sqlite) => "main",
            _ => "public",
        }
    }

    /// A drawn table as it is in the design, or in the database if it is going away.
    pub fn drawn_table(&self, table: usize) -> Option<&Table> {
        let key = self.key(table)?;
        let model = self.source.as_ref()?.model.as_ref()?;
        model.tables.iter().find(|t| t.id.as_str() == key.id)
    }

    /// A row of the drawing, unless it is about to change.
    pub fn drawn_column(&self, table: usize, row: usize) -> Option<&Column> {
        let drawn = self.scene.as_ref()?.graph().tables.get(table)?;
        let column = self.drawn_table(table)?.columns.get(row)?;
        (column.name == drawn.columns.get(row)?.name).then_some(column)
    }

    /// Creates a foreign key between two rows of the drawing. The key goes in the table whose
    /// column can repeat, whichever end the user started from.
    pub fn link(&mut self, from: (usize, usize), to: (usize, usize)) {
        self.finish_draft();
        let is_key = |(table, row): (usize, usize)| {
            let graph = self.scene.as_ref()?.graph();
            let table = graph.tables.get(table)?;
            let column = table.columns.get(row)?;
            let alone = table.columns.iter().filter(|c| c.primary_key).count() == 1;
            Some(column.unique || (column.primary_key && alone))
        };
        let is_backwards = is_key(from) == Some(true) && is_key(to) == Some(false);
        let (from, to) = if is_backwards { (to, from) } else { (from, to) };
        let ids = |(table, row): (usize, usize)| {
            let column = self.drawn_column(table, row)?;
            Some((self.drawn_table(table)?.id.clone(), column.id.clone()))
        };
        if let (Some((table, column)), Some((target, referenced))) = (ids(from), ids(to)) {
            self.selected = Some(from.0);
            self.edit(&Edit::AddForeignKey {
                table,
                columns: vec![column],
                target,
                referenced: vec![referenced],
            });
        }
    }

    /// Where an object of the design is drawn, if it is a table.
    pub fn table_of(&self, id: &ObjectId) -> Option<usize> {
        self.keys.iter().position(|key| key.id == id.as_str())
    }

    pub fn is_removed(&self, table: usize) -> bool {
        let graph = self.scene.as_ref().map(|s| s.graph());
        let table = graph.and_then(|g| g.tables.get(table));
        table.is_some_and(|t| t.mark == Mark::Removed)
    }
}

#[cfg(test)]
#[path = "design_tests.rs"]
pub mod tests;
