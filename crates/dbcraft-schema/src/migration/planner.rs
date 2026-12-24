use std::collections::{BTreeSet, HashMap, HashSet};

use dbcraft_core::domain::schema::{
    Column, DestructiveChange, MigrationOptions, MigrationPlan, MigrationStep, ObjectId,
    OpaqueKind, OpaqueObject, QualifiedName, Risk, SchemaModel, StepPhase, Table,
};
use dbcraft_core::EngineKind;

use super::dependents::dependents;
use super::lookup::Lookup;
use super::{checks, postgres, sqlite};
use crate::ddl::{creation_order, Node};
use crate::diff::{compare, opaque_label, Action, Change, Ids, Links};
use crate::sql_text::identifiers;

/// Steps that turn `from`, the current schema, into `to`.
pub fn plan_migration(
    from: &SchemaModel,
    to: &SchemaModel,
    options: MigrationOptions,
) -> MigrationPlan {
    let (diff, links) = compare(from, to, Ids::Exact);
    let mut planner = Planner {
        from: Lookup::new(from),
        to: Lookup::new(to),
        links,
        changes: diff.changes,
        options,
        opening: Vec::new(),
        drafts: Vec::new(),
        unsupported: Vec::new(),
        recreated: Vec::new(),
    };
    if from.engine != to.engine {
        let message = "el diseño es de otro motor: conviértelo antes".to_string();
        planner.unsupported.push(message);
    } else {
        planner.refuse_unknown_definitions();
        match to.engine {
            EngineKind::Postgres => postgres::plan(&mut planner),
            EngineKind::Sqlite => sqlite::plan(&mut planner),
        }
    }
    planner.finish()
}

pub(crate) struct Planner<'a> {
    pub(crate) from: Lookup<'a>,
    pub(crate) to: Lookup<'a>,
    pub(crate) links: Links,
    pub(crate) changes: Vec<Change>,
    pub(crate) options: MigrationOptions,
    pub(crate) opening: Vec<String>,
    /// Steps with their place in the plan. Those with the same place keep their order.
    drafts: Vec<(u8, MigrationStep)>,
    pub(crate) unsupported: Vec<String>,
    /// PostgreSQL views that are dropped to be created again, by their current name.
    pub(crate) recreated: Vec<(ObjectId, QualifiedName)>,
}

impl<'a> Planner<'a> {
    pub(crate) fn step(&mut self, place: u8, risk: Risk, explanation: String, sql: String) {
        self.step_in(StepPhase::Transaction, place, risk, explanation, sql);
    }

    pub(crate) fn step_in(
        &mut self,
        phase: StepPhase,
        place: u8,
        risk: Risk,
        explanation: String,
        sql: String,
    ) {
        let step = MigrationStep {
            sql,
            explanation,
            risk,
            phase,
        };
        self.drafts.push((place, step));
    }

    pub(crate) fn refuse(&mut self, action: &Action, reason: &str) {
        self.unsupported.push(format!("{action}: {reason}"));
    }

    /// SQL of the steps so far.
    pub(crate) fn sql_so_far(&self) -> impl Iterator<Item = &str> {
        self.drafts.iter().map(|(_, step)| step.sql.as_str())
    }

    pub(crate) fn old_id(&self, new: &ObjectId) -> Option<&ObjectId> {
        self.links.get(new)
    }

    /// The current version of a table of the design.
    pub(crate) fn old_table(&self, new: &Table) -> Option<&'a Table> {
        self.from.table(self.old_id(&new.id)?)
    }

    pub(crate) fn old_column(&self, new: &Column) -> Option<&'a Column> {
        let (_, column) = self.from.column(self.old_id(&new.id)?)?;
        Some(column)
    }

    /// Tables in both schemas, as they are and as they have to be.
    pub(crate) fn table_pairs(&self) -> Vec<(&'a Table, &'a Table)> {
        let tables = self.to.model.tables.iter();
        tables
            .filter_map(|new| Some((self.old_table(new)?, new)))
            .collect()
    }

    fn refuse_unknown_definitions(&mut self) {
        for change in self.changes.clone() {
            if let Action::CreateOpaque(..) | Action::AlterOpaque(..) = &change.action {
                let object = self.to.opaque(&change.object);
                if object.is_some_and(|o| o.definition.is_none()) {
                    self.refuse(&change.action, "no se conoce su definición");
                }
            }
        }
    }

    /// Replaces the objects kept as text: which ones to remove, and which ones to create once
    /// everything they use is ready. Views that depend on `seeds` are recreated unchanged.
    pub(crate) fn opaque_work(&mut self, seeds: &[&QualifiedName]) -> OpaqueWork<'a> {
        let mut drop = HashSet::new();
        let mut create = HashSet::new();
        let mut recreated: Vec<QualifiedName> = Vec::new();
        for change in &self.changes {
            match &change.action {
                Action::DropOpaque(..) => {
                    drop.insert(change.object.clone());
                }
                Action::CreateOpaque(..) => {
                    create.insert(change.object.clone());
                }
                // Functions are replaced in place, without disturbing whoever uses them.
                Action::AlterOpaque(OpaqueKind::Function, _) => {
                    create.insert(change.object.clone());
                }
                // SQLite only knows how to rename tables.
                Action::RenameOpaque { kind, .. }
                    if self.to.model.engine == EngineKind::Postgres || kind.holds_data() => {}
                Action::AlterOpaque(..) | Action::RenameOpaque { .. } => {
                    create.insert(change.object.clone());
                    if let Some(old) = self.links.get(&change.object) {
                        drop.insert(old.clone());
                        recreated.extend(self.from.opaque(old).map(|o| o.name.clone()));
                    }
                }
                _ => {}
            }
        }
        let mut all_seeds = seeds.to_vec();
        all_seeds.extend(recreated.iter());
        let affected = dependents(self.from.model, &all_seeds, &self.options.search_path);
        let new_ids: HashMap<_, _> = self.links.iter().map(|(new, old)| (old, new)).collect();
        let mut unchanged = HashSet::new();
        let mut guessed = HashMap::new();
        for dependent in affected {
            let object = dependent.object;
            if !drop.insert(object.id.clone()) {
                continue;
            }
            if let Some(new) = new_ids.get(&object.id) {
                create.insert((*new).clone());
                unchanged.insert((*new).clone());
                guessed.extend(dependent.guessed.map(|name| (object.id.clone(), name)));
            }
        }

        let order = |model: &'a SchemaModel, wanted: &HashSet<ObjectId>| {
            let mut objects: Vec<&'a OpaqueObject> = Vec::new();
            for node in creation_order(model, &self.options.search_path) {
                if let Node::Opaque(object) = node {
                    objects.push(object);
                }
            }
            let mut late: Vec<_> = model.opaque.iter().collect();
            late.retain(|o| o.kind > OpaqueKind::MaterializedView);
            late.sort_by(|a, b| a.kind.cmp(&b.kind));
            objects.extend(late);
            objects.retain(|o| wanted.contains(&o.id));
            objects
        };
        let mut drop = order(self.from.model, &drop);
        drop.reverse();
        let work = OpaqueWork {
            drop,
            create: order(self.to.model, &create),
            unchanged,
            guessed,
        };
        self.refuse_stale_texts(&work);
        work
    }

    /// The engine rewrites the views when a column is renamed, but the design keeps their
    /// previous text. Recreating them from it would leave them broken.
    fn refuse_stale_texts(&mut self, work: &OpaqueWork) {
        let mut old_names = HashSet::new();
        for change in &self.changes {
            if let Action::RenameColumn { from, .. } = &change.action {
                old_names.insert(from.to_ascii_lowercase());
            }
        }
        for object in &work.create {
            let sql = object.definition.as_deref().unwrap_or_default();
            let is_stale = work.unchanged.contains(&object.id)
                && identifiers(sql).any(|name| old_names.contains(&name.to_ascii_lowercase()));
            if is_stale {
                self.unsupported.push(format!(
                    "{} «{}» usa una columna que cambia de nombre y además hay que recrearla: \
                     aplica primero los cambios de nombre y después el resto",
                    opaque_label(&object.kind),
                    object.name
                ));
            }
        }
    }

    fn finish(mut self) -> MigrationPlan {
        let checks = checks::data_checks(&self);
        let mut databases = BTreeSet::new();
        for change in &self.changes {
            let found = self.to.get(&change.object);
            if let Some(object) = found.or_else(|| self.from.get(&change.object)) {
                databases.insert(super::schema_of(object).to_string());
            }
        }
        let destructive = self.changes.iter().filter(|c| c.risk == Risk::Destructive);
        let destructive = destructive
            .map(|change| DestructiveChange {
                object: change.object.clone(),
                description: change.action.to_string(),
            })
            .collect();
        self.drafts
            .sort_by_key(|(place, step)| (step.phase, *place));
        MigrationPlan {
            engine: self.to.model.engine,
            options: self.options,
            opening: self.opening,
            checks,
            steps: self.drafts.into_iter().map(|(_, step)| step).collect(),
            destructive,
            unsupported: self.unsupported,
            databases: databases.into_iter().collect(),
        }
    }
}

pub(crate) struct OpaqueWork<'a> {
    /// Dependents first.
    pub(crate) drop: Vec<&'a OpaqueObject>,
    /// Dependents last.
    pub(crate) create: Vec<&'a OpaqueObject>,
    /// Those of `create` that stay the same and are only there because of what they use.
    pub(crate) unchanged: HashSet<ObjectId>,
    /// Those of `drop` that are only there because they may be using this other object.
    guessed: HashMap<ObjectId, QualifiedName>,
}

impl OpaqueWork<'_> {
    pub(crate) fn explain_drop(&self, object: &OpaqueObject) -> String {
        let label = opaque_label(&object.kind);
        let returns = self
            .create
            .iter()
            .any(|new| new.kind == object.kind && (new.name == object.name || new.id == object.id));
        if let Some(used) = self.guessed.get(&object.id) {
            format!(
                "Quitar {label} «{}» por si usa «{used}»: su texto no dice de qué esquema es «{}»",
                object.name, used.name
            )
        } else if returns {
            format!(
                "Quitar {label} «{}» mientras cambia lo que usa",
                object.name
            )
        } else {
            format!("Eliminar {label} «{}»", object.name)
        }
    }

    pub(crate) fn explain_create(&self, object: &OpaqueObject) -> String {
        let label = opaque_label(&object.kind);
        let verb = if self.unchanged.contains(&object.id) {
            "Volver a crear"
        } else {
            "Crear"
        };
        format!("{verb} {label} «{}»", object.name)
    }
}
