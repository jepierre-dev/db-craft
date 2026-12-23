use dbcraft_core::domain::schema::{ConstraintKind, ObjectId, SchemaModel};
use dbcraft_design::{Applied, Design, Edit};
use dbcraft_schema::{Problem, Severity};

use super::draft::{Draft, Field};
use super::review::Review;

/// A design in the hands of the user: what they are changing and what is wrong with it.
pub struct Editing {
    pub design: Design,
    /// Of the design as it is now.
    pub problems: Vec<Problem>,
    /// What the last edit dragged along, or why it was refused.
    pub notice: Option<Notice>,
    pub draft: Option<Draft>,
    /// Column with all its details in view.
    pub column: Option<ObjectId>,
    /// Field that takes the keyboard as soon as it is on the screen.
    pub focus: Option<Field>,
    pub review: Option<Review>,
    /// A foreign key being chosen in the panel.
    pub new_key: Option<NewKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewKey {
    pub table: ObjectId,
    pub column: Option<ObjectId>,
    pub target: Option<KeyTarget>,
}

/// A column that a foreign key can reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyTarget {
    pub table: ObjectId,
    pub column: ObjectId,
    pub label: String,
}

/// Every column that identifies a row by itself.
pub fn key_targets(model: &SchemaModel) -> Vec<KeyTarget> {
    let mut found = Vec::new();
    for table in &model.tables {
        for constraint in &table.constraints {
            let (ConstraintKind::PrimaryKey { columns } | ConstraintKind::Unique { columns }) =
                &constraint.kind
            else {
                continue;
            };
            if let [name] = columns.as_slice() {
                found.extend(table.column(name).map(|column| KeyTarget {
                    table: table.id.clone(),
                    column: column.id.clone(),
                    label: format!("{}.{name}", table.name.name),
                }));
            }
        }
    }
    found.sort_by(|a, b| a.label.cmp(&b.label));
    found
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub is_error: bool,
}

impl Editing {
    pub fn new(base: SchemaModel) -> Self {
        Self {
            design: Design::new(base),
            problems: Vec::new(),
            notice: None,
            draft: None,
            column: None,
            focus: None,
            review: None,
            new_key: None,
        }
    }

    /// Returns what it created, or `None` if it was refused, and then the notice says why.
    pub fn apply(&mut self, edit: &Edit) -> Option<Applied> {
        let revision = self.design.revision();
        match self.design.apply(edit) {
            Ok(applied) => {
                if self.design.revision() != revision {
                    self.changed();
                    self.notice = (!applied.effects.is_empty()).then(|| Notice {
                        text: applied.effects.join(". ") + ".",
                        is_error: false,
                    });
                }
                Some(applied)
            }
            Err(error) => {
                self.notice = Some(Notice {
                    text: error.to_string(),
                    is_error: true,
                });
                None
            }
        }
    }

    pub fn undo(&mut self) {
        if self.design.undo() {
            self.changed();
        }
    }

    pub fn redo(&mut self) {
        if self.design.redo() {
            self.changed();
        }
    }

    fn changed(&mut self) {
        self.problems = self.design.problems();
        self.notice = None;
        self.review = None;
    }

    pub fn errors(&self) -> usize {
        let errors = self.problems.iter();
        errors.filter(|p| p.severity == Severity::Error).count()
    }

    pub fn problems_of<'a>(&'a self, object: &'a ObjectId) -> impl Iterator<Item = &'a Problem> {
        self.problems.iter().filter(move |p| &p.object == object)
    }
}
