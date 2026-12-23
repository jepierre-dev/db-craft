use dbcraft_core::domain::schema::{EnumType, OpaqueKind, OpaqueObject, QualifiedName};

use super::matching::match_objects;
use super::{candidates, Action, Comparison, Risk};
use crate::sql_text::normalized;

impl Comparison {
    pub(super) fn enums(&mut self, old: &[EnumType], new: &[EnumType]) {
        let side = |enums: &[EnumType]| {
            let keys = enums.iter();
            keys.map(|e| (self.object_key(&e.name), e.values.join("\0")))
                .collect()
        };
        let matches = match_objects(
            &candidates(old.iter().map(|e| &e.id), side(old)),
            &candidates(new.iter().map(|e| &e.id), side(new)),
            self.ids,
        );
        for pair in &matches.pairs {
            let (from, to) = (&old[pair.from], &new[pair.to]);
            self.link(&from.id, &to.id);
            self.renames.add_object(&from.name, &to.name);
            self.enum_type(from, to);
        }
        for &i in &matches.added {
            let action = Action::CreateEnum(new[i].name.clone());
            self.push(&new[i].id, action, Risk::Safe);
        }
        for &i in &matches.removed {
            // It fails while a column uses it, and if none does there is nothing to lose.
            let action = Action::DropEnum(old[i].name.clone());
            self.push(&old[i].id, action, Risk::Caution);
        }
    }

    fn enum_type(&mut self, from: &EnumType, to: &EnumType) {
        if from.name != to.name {
            let action = Action::RenameEnum {
                from: from.name.clone(),
                to: to.name.clone(),
            };
            self.push(&to.id, action, Risk::Caution);
        }
        for value in to.values.iter().filter(|v| !from.values.contains(v)) {
            let action = Action::AddEnumValue {
                name: to.name.clone(),
                value: value.clone(),
            };
            self.push(&to.id, action, Risk::Safe);
        }
        for value in from.values.iter().filter(|v| !to.values.contains(v)) {
            // Rows with that value have to be given another one.
            let action = Action::DropEnumValue {
                name: to.name.clone(),
                value: value.clone(),
            };
            self.push(&to.id, action, Risk::Destructive);
        }
        let kept = from.values.iter().filter(|v| to.values.contains(v));
        let expected = to.values.iter().filter(|v| from.values.contains(v));
        if !kept.eq(expected) {
            let action = Action::ReorderEnum(to.name.clone());
            self.push(&to.id, action, Risk::Caution);
        }
        if from.comment != to.comment {
            let action = Action::CommentEnum(to.name.clone());
            self.push(&to.id, action, Risk::Safe);
        }
    }

    pub(super) fn opaque(
        &mut self,
        old: &[OpaqueObject],
        new: &[OpaqueObject],
        dropped_tables: &[&QualifiedName],
    ) {
        let shape = |object: &OpaqueObject, definition: Option<String>| {
            let text = definition.unwrap_or_else(|| object.name.to_string());
            format!("{:?} {text}", object.kind)
        };
        let key = |object: &OpaqueObject, parent: Option<QualifiedName>| {
            let parent = parent.map(|p| p.to_string()).unwrap_or_default();
            let name = self.object_key(&object.name)?;
            Some(format!("{:?} {name} {}", object.kind, self.key(&parent)))
        };
        let before: Vec<_> = old
            .iter()
            .map(|o| {
                let text = |sql: &String| self.renames.definition(sql, o.parent.as_ref());
                let parent = o.parent.as_ref().map(|p| self.renames.object(p));
                (key(o, parent), shape(o, o.definition.as_ref().map(text)))
            })
            .collect();
        let after: Vec<_> = new
            .iter()
            .map(|o| {
                let text = |sql: &String| normalized(sql);
                let name = key(o, o.parent.clone());
                (name, shape(o, o.definition.as_ref().map(text)))
            })
            .collect();
        let matches = match_objects(
            &candidates(old.iter().map(|o| &o.id), before.clone()),
            &candidates(new.iter().map(|o| &o.id), after.clone()),
            self.ids,
        );
        for &i in &matches.added {
            let object = &new[i];
            let action = Action::CreateOpaque(object.kind.clone(), object.name.clone());
            self.push(&object.id, action, creation_risk(&object.kind));
        }
        for pair in &matches.pairs {
            let (from, to) = (&old[pair.from], &new[pair.to]);
            self.link(&from.id, &to.id);
            if to.definition.is_none() {
                let message = format!("No se puede comparar «{}»: falta su definición", to.name);
                self.diff.warnings.push(message);
            } else if before[pair.from].1 != after[pair.to].1 {
                let action = Action::AlterOpaque(to.kind.clone(), to.name.clone());
                self.push(&to.id, action, removal_risk(&to.kind));
            }
            // The names of settings and comments are only labels.
            let has_own_name = !matches!(
                to.kind,
                OpaqueKind::Setting | OpaqueKind::Comment | OpaqueKind::PartitionAttachment
            );
            if has_own_name && from.name != to.name {
                let action = Action::RenameOpaque {
                    kind: to.kind.clone(),
                    from: from.name.clone(),
                    to: to.name.clone(),
                };
                self.push(&to.id, action, Risk::Caution);
            }
        }
        for &i in &matches.removed {
            let object = &old[i];
            let parent = object.parent.as_ref();
            // Whatever belongs to a table goes away with it.
            if parent.is_some_and(|parent| dropped_tables.contains(&parent)) {
                continue;
            }
            let action = Action::DropOpaque(object.kind.clone(), object.name.clone());
            self.push(&object.id, action, removal_risk(&object.kind));
        }
    }
}

fn creation_risk(kind: &OpaqueKind) -> Risk {
    match kind {
        // They act on data that already exists, or change what other users can see and do.
        OpaqueKind::Constraint
        | OpaqueKind::ForeignKey
        | OpaqueKind::Rule
        | OpaqueKind::Trigger
        | OpaqueKind::Policy
        | OpaqueKind::Setting
        | OpaqueKind::PartitionAttachment => Risk::Caution,
        _ => Risk::Safe,
    }
}

/// Also used for changes: without knowing the structure, the worst case has to be assumed.
fn removal_risk(kind: &OpaqueKind) -> Risk {
    match kind {
        kind if kind.holds_data() => Risk::Destructive,
        OpaqueKind::Comment => Risk::Safe,
        _ => Risk::Caution,
    }
}
