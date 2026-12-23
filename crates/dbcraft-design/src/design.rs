use dbcraft_core::domain::schema::{Column, ObjectId, SchemaModel, Table};
use dbcraft_schema::Problem;

use crate::edit::{Edit, EditError};
use crate::patch::Patch;
use crate::status::{statuses, Status, Statuses};
use crate::{dragged, edits, problems, removed};

/// A schema being changed. `base` is the one in the database and never changes.
#[derive(Debug, Clone)]
pub struct Design {
    base: SchemaModel,
    current: SchemaModel,
    done: Vec<Step>,
    undone: Vec<Step>,
    statuses: Statuses,
    /// Goes up with every change, so that whatever is computed from the design knows its age.
    revision: u64,
}

#[derive(Debug, Clone)]
struct Step {
    label: &'static str,
    patch: Patch,
}

/// What came out of an edit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    /// The object it created.
    pub created: Option<ObjectId>,
    /// What else had to change because of it, in Spanish and ready to be shown.
    pub effects: Vec<String>,
}

impl Design {
    pub fn new(base: SchemaModel) -> Self {
        Self::resumed(base.clone(), base)
    }

    /// A design that already has changes over `base`.
    pub fn resumed(base: SchemaModel, current: SchemaModel) -> Self {
        Self {
            statuses: statuses(&base, &current),
            base,
            current,
            done: Vec::new(),
            undone: Vec::new(),
            revision: 0,
        }
    }

    pub fn base(&self) -> &SchemaModel {
        &self.base
    }

    pub fn current(&self) -> &SchemaModel {
        &self.current
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// All or nothing: if it is refused, the design stays as it was.
    pub fn apply(&mut self, edit: &Edit) -> Result<Applied, EditError> {
        let mut next = self.current.clone();
        let applied = edits::apply(&mut next, edit)?;
        let patch = Patch::between(&self.current, &next);
        if !patch.is_empty() {
            self.done.push(Step {
                label: edit.label(),
                patch,
            });
            self.undone.clear();
            self.current = next;
            self.changed();
        }
        Ok(applied)
    }

    pub fn undo(&mut self) -> bool {
        let Some(step) = self.done.pop() else {
            return false;
        };
        step.patch.undo(&mut self.current);
        self.undone.push(step);
        self.changed();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.undone.pop() else {
            return false;
        };
        step.patch.redo(&mut self.current);
        self.done.push(step);
        self.changed();
        true
    }

    pub fn undo_label(&self) -> Option<&'static str> {
        self.done.last().map(|step| step.label)
    }

    pub fn redo_label(&self) -> Option<&'static str> {
        self.undone.last().map(|step| step.label)
    }

    fn changed(&mut self) {
        self.statuses = statuses(&self.base, &self.current);
        self.revision += 1;
    }

    /// Whether there is something to apply. Doing something and its opposite leaves nothing.
    pub fn has_changes(&self) -> bool {
        !self.statuses.is_empty()
    }

    pub fn status(&self, object: &ObjectId) -> Option<Status> {
        self.statuses.get(object).copied()
    }

    pub fn table(&self, id: &ObjectId) -> Option<&Table> {
        self.current.tables.iter().find(|t| &t.id == id)
    }

    pub fn base_table(&self, id: &ObjectId) -> Option<&Table> {
        self.base.tables.iter().find(|t| &t.id == id)
    }

    /// The column as it is in the database.
    pub fn base_column(&self, id: &ObjectId) -> Option<&Column> {
        let columns = self.base.tables.iter().flat_map(|t| &t.columns);
        columns.into_iter().find(|c| &c.id == id)
    }

    /// The design together with the tables, columns and foreign keys that it removes, to draw
    /// what goes away next to what stays. It is not a schema: names may be repeated.
    pub fn with_removed(&self) -> SchemaModel {
        removed::with_removed(&self.base, &self.current)
    }

    /// What nobody asked to remove but goes away with something else, in Spanish.
    pub fn dragged(&self) -> Vec<String> {
        dragged::dragged(&self.base, &self.current)
    }

    /// What is wrong because of the changes. What was already like that in the database is not
    /// the fault of the design.
    pub fn problems(&self) -> Vec<Problem> {
        problems::problems(&self.base, &self.current)
    }
}
