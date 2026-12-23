//! Foreign keys, as pairs of relations.
use dbcraft_core::domain::schema::{ForeignKey, OpaqueKind, QualifiedName};

use super::{Link, Place, SchemaIndex};
use crate::text::Text;

impl SchemaIndex {
    fn find(&self, name: &QualifiedName) -> Option<u32> {
        let mut same = self.named(&name.name).iter().copied();
        same.find(|&i| self.name(i).schema == name.schema)
    }

    pub(super) fn read_links(&self) -> Vec<Link> {
        let mut links = Vec::new();
        for (from, relation) in self.relations.iter().enumerate() {
            let Place::Table(table) = relation.place else {
                continue;
            };
            for (constraint, key) in self.model.tables[table as usize].foreign_keys() {
                let name = constraint.name.clone().unwrap_or_default();
                links.extend(self.link(from as u32, name, key));
            }
        }
        // Those of partitioned tables, which are kept as text.
        let keys = self
            .model
            .opaque
            .iter()
            .filter(|o| o.kind == OpaqueKind::ForeignKey);
        for key in keys {
            let from = key.parent.as_ref().and_then(|parent| self.find(parent));
            let parsed = key
                .definition
                .as_deref()
                .and_then(|sql| self.parse_key(sql));
            if let (Some(from), Some(parsed)) = (from, parsed) {
                links.extend(self.link(from, key.name.name.clone(), &parsed));
            }
        }
        links
    }

    fn link(&self, from: u32, name: String, key: &ForeignKey) -> Option<Link> {
        let to = self.find(&key.referenced_table)?;
        let pairs = key
            .columns
            .iter()
            .cloned()
            .zip(key.referenced_columns.iter().cloned());
        (key.columns.len() == key.referenced_columns.len()).then(|| Link {
            from,
            to,
            name,
            columns: pairs.collect(),
        })
    }

    fn parse_key(&self, sql: &str) -> Option<ForeignKey> {
        let text = Text::new(sql, self.engine());
        let list = |open: usize| -> Option<Vec<String>> {
            let parts = text.split(text.group(open)?, ",");
            parts.iter().map(|part| text.name(part.0)).collect()
        };
        let references = (0..text.len()).find(|&i| text.keyword(i) == "REFERENCES")?;
        let key = (0..references).find(|&i| text.keyword(i) == "FOREIGN")?;
        let (mut path, end) = text.path(references + 1)?;
        let name = path.pop()?;
        Some(ForeignKey {
            columns: list(key + 2)?,
            referenced_table: QualifiedName::new(path.pop().unwrap_or_default(), name),
            referenced_columns: list(end)?,
            on_delete: Default::default(),
            on_update: Default::default(),
        })
    }
}
