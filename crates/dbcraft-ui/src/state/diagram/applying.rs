//! From a design to the database, and back to a design over what the database has become.

use std::sync::Arc;
use std::time::Instant;

use dbcraft_core::domain::schema::{MigrationError, SchemaModel};
use dbcraft_design::Design;
use dbcraft_diagram::{Mark, Rect};
use dbcraft_schema::{differences, reconcile, Differences, MigrationResult};

use super::{DiagramSource, DiagramState, TableKey};

pub struct Applying {
    pub work_id: u64,
    pub started: Instant,
    /// The user has asked to stop it.
    pub interrupted: bool,
}

/// A table that the database knows by another identity since the design was applied.
pub struct KeptPlace {
    pub was: TableKey,
    pub key: TableKey,
    /// Where it is drawn.
    pub rect: Rect,
}

/// What a plan left done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub steps: usize,
    pub backups: Vec<String>,
    pub notes: Vec<String>,
    /// The database is not what was designed.
    pub structural: Vec<String>,
    /// The engine writes these in another way.
    pub rewritten: Vec<String>,
}

/// How a console keeps a database busy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Transaction,
    Query,
    /// The rest of the rows of a result, which nobody has asked for yet.
    Read,
}

/// Why a plan did not end, in Spanish and ready to be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub title: &'static str,
    /// One line per reason.
    pub reasons: Vec<String>,
    /// What remains done.
    pub state: String,
    pub backups: Vec<String>,
    /// Who may be in the way.
    pub hint: Option<String>,
    /// The database is no longer the one of the plan, or it may not be.
    pub is_stale: bool,
}

impl Failure {
    /// `consoles` are the ones of this app that may be in the way.
    pub fn new(error: MigrationError, consoles: &[(String, Hold)]) -> Self {
        const NOTHING: &str = "No se cambió nada.";
        let hint = error.is_in_use().then(|| in_the_way(consoles));
        let failed = match error.is_uncertain() {
            true => "No se sabe si el cambio se aplicó",
            false => "El cambio falló",
        };
        let (title, reasons, state, backups, is_stale) = match error {
            MigrationError::Rejected(reason) => (
                "No se puede aplicar el plan",
                vec![capitalized(&reason)],
                NOTHING.to_string(),
                Vec::new(),
                false,
            ),
            MigrationError::Conflict(reasons) => (
                "La base cambió desde que se leyó",
                reasons,
                NOTHING.to_string(),
                Vec::new(),
                true,
            ),
            MigrationError::Data(problems) => (
                "Los datos que ya hay impiden el cambio",
                problems
                    .into_iter()
                    .map(|p| capitalized(&p.message))
                    .collect(),
                NOTHING.to_string(),
                Vec::new(),
                false,
            ),
            MigrationError::Failed {
                reason,
                state,
                backups,
                ..
            } => {
                let nothing_done =
                    state.starts_with("No se cambió nada") || state.starts_with("Se deshizo todo");
                let state = format!("{}.", state.trim_end_matches('.'));
                (failed, vec![reason], state, backups, !nothing_done)
            }
        };
        Self {
            title,
            reasons,
            state,
            backups,
            hint,
            is_stale,
        }
    }
}

fn in_the_way(consoles: &[(String, Hold)]) -> String {
    if consoles.is_empty() {
        return "Ninguna consola de DB Craft tiene nada abierto en esta conexión: puede ser otro \
                programa."
            .to_string();
    }
    let consoles: Vec<String> = consoles
        .iter()
        .map(|(name, hold)| match hold {
            Hold::Transaction => {
                format!("«{name}» tiene una transacción abierta: confírmala o deshazla")
            }
            Hold::Query => format!("«{name}» está ejecutando una consulta: espera o cancélala"),
            Hold::Read => format!("«{name}» tiene filas sin leer: cierra esa lectura"),
        })
        .collect();
    format!(
        "Puede ser una consola de DB Craft. {}. Después vuelve a intentarlo.",
        consoles.join(". ")
    )
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + letters.as_str(),
        None => String::new(),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefreshPrompt {
    /// What changed in the database that the design changes too.
    pub conflicts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScriptCopy {
    #[default]
    NotAsked,
    Saving,
    Saved,
    Failed(String),
}

impl DiagramState {
    /// The plan is done: the design goes on from what the database is now. Returns the tables
    /// whose place has to be saved again, because they did not have this identity until now.
    pub fn applied(&mut self, result: MigrationResult, steps: usize) -> Vec<KeptPlace> {
        let Some(editing) = &mut self.editing else {
            return Vec::new();
        };
        // Without a new reading, the design is the best that is known.
        let was_read = result.schema.is_some();
        let schema = result.schema;
        let schema = schema.unwrap_or_else(|| editing.design.current().clone());
        let outcome = Outcome {
            steps,
            backups: result.report.backups,
            notes: result.report.notes,
            structural: result.differences.structural,
            rewritten: result.differences.rewritten,
        };
        let moved = self.places_to_keep(&schema);
        let kept: Vec<TableKey> = moved.iter().map(|k| k.key.clone()).collect();
        self.by_hand.extend(kept);
        if let Some(editing) = &mut self.editing {
            editing.restart(Design::new(schema.clone()));
            editing.outcome = Some(outcome);
        }
        let source = DiagramSource::from_model(schema);
        self.known = source.model.clone().filter(|_| was_read);
        self.read_at = was_read.then(Instant::now);
        // Whatever was read before this, or could not be, is of no use now.
        self.late = None;
        self.error = None;
        self.source = Some(Arc::new(source));
        self.draw_in_place();
        moved
    }

    fn places_to_keep(&self, schema: &SchemaModel) -> Vec<KeptPlace> {
        let Some(scene) = &self.scene else {
            return Vec::new();
        };
        let by_hand = |key: &TableKey| self.by_hand.iter().any(|k| k.is_same(key));
        let drawn = scene.graph().tables.iter().zip(scene.table_rects());
        let places = self
            .keys
            .iter()
            .zip(drawn)
            .filter_map(|(key, (drawn, rect))| {
                if drawn.mark == Mark::Removed || !(key.is_new() || by_hand(key)) {
                    return None;
                }
                let mut tables = schema.tables.iter();
                let table = tables.find(|t| t.name.schema == key.schema && t.name.name == key.name);
                let id = table?.id.as_str();
                let (was, rect) = (key.clone(), *rect);
                let key = TableKey {
                    id: id.to_string(),
                    ..key.clone()
                };
                (!by_hand(&key)).then_some(KeptPlace { was, key, rect })
            });
        places.collect()
    }

    /// Takes a database that has been read again. If there were changes to keep and they do not
    /// fit in it, the design stays as it was and the question comes back with the reasons.
    pub fn rebase(&mut self, source: DiagramSource) -> Option<DiagramSource> {
        self.keeps_changes = false;
        let (Some(editing), Some(model)) = (&mut self.editing, &source.model) else {
            return Some(source);
        };
        let model = model.as_ref().clone();
        if !editing.design.has_changes() {
            editing.restart(Design::new(model));
            return Some(source);
        }
        // It was applied after all, by a change whose end nobody could tell or by somebody else.
        if differences(editing.design.current(), &model) == Differences::default() {
            editing.restart(Design::new(model));
            return Some(source);
        }
        match reconcile(editing.design.base(), editing.design.current(), &model) {
            Ok(merged) => {
                editing.restart(Design::resumed(model, merged));
                Some(DiagramSource::from_design(&editing.design))
            }
            Err(conflicts) => {
                self.refresh_prompt = Some(RefreshPrompt { conflicts });
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "applying_tests.rs"]
mod tests;
