use std::collections::HashMap;

use dbcraft_core::{ParameterValue, TableQuery};
use uuid::Uuid;

use crate::runtime::Epoch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterKind {
    Text,
    Number,
    Null,
}

/// What the user typed for a parameter. Remembered by name, in memory only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterEntry {
    pub kind: ParameterKind,
    pub text: String,
}

impl ParameterEntry {
    pub fn value(&self) -> Option<ParameterValue> {
        match self.kind {
            ParameterKind::Text => Some(ParameterValue::text(self.text.clone())),
            ParameterKind::Number => ParameterValue::number(&self.text),
            ParameterKind::Null => Some(ParameterValue::null()),
        }
    }
}

/// What to do once the values are known.
pub enum ParameterUse {
    RunStatements,
    /// The parameters come from the filter of a table.
    ListTable(TableQuery),
}

/// Dialog asking for the values of the `:name` parameters before running something.
pub struct ParameterPrompt {
    pub tab_id: Uuid,
    /// Connection the user was looking at. If it changes, nothing runs.
    pub epoch: Epoch,
    pub statements: Vec<String>,
    pub purpose: ParameterUse,
    pub fields: Vec<(String, ParameterEntry)>,
    /// Gives the keyboard to the first field on the next frame.
    pub focus: bool,
}

impl ParameterPrompt {
    pub fn new(
        tab_id: Uuid,
        epoch: Epoch,
        statements: Vec<String>,
        names: Vec<String>,
        remembered: &HashMap<String, ParameterEntry>,
    ) -> Self {
        let fields = names
            .into_iter()
            .map(|name| {
                let entry = remembered.get(&name).cloned().unwrap_or(ParameterEntry {
                    kind: ParameterKind::Text,
                    text: String::new(),
                });
                (name, entry)
            })
            .collect();
        Self {
            tab_id,
            epoch,
            statements,
            purpose: ParameterUse::RunStatements,
            fields,
            focus: true,
        }
    }

    /// `None` while some number is not valid.
    pub fn values(&self) -> Option<HashMap<String, ParameterValue>> {
        self.fields
            .iter()
            .map(|(name, entry)| Some((name.clone(), entry.value()?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_values_and_requires_valid_numbers() {
        let number = |text: &str| ParameterEntry {
            kind: ParameterKind::Number,
            text: text.to_string(),
        };
        let remembered = HashMap::from([("id".to_string(), number("7"))]);
        let names = vec!["id".to_string(), "nombre".to_string()];
        let mut prompt = ParameterPrompt::new(Uuid::nil(), 1, Vec::new(), names, &remembered);
        assert_eq!(prompt.fields[0].1.text, "7");
        assert_eq!(prompt.fields[1].1.kind, ParameterKind::Text);
        assert_eq!(prompt.values().unwrap().len(), 2);
        prompt.fields[0].1 = number("siete");
        assert!(prompt.values().is_none());
    }
}
