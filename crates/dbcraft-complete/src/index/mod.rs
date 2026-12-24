use std::cmp::Ordering;
use std::mem::size_of;
use std::sync::Arc;

use dbcraft_core::domain::schema::{
    Column, EnumType, OpaqueKind, OpaqueObject, QualifiedName, SchemaModel,
};
use dbcraft_core::EngineKind;

use crate::text::Text;
use crate::ProposalKind;

mod build;
mod links;

/// What makes it fast to look names up in a schema. It never changes: when the schema does,
/// build another one, away from the thread of the interface, and replace it (see `IndexSlot`).
#[derive(Debug)]
pub struct SchemaIndex {
    model: Arc<SchemaModel>,
    /// In the order they are looked up in SQLite, which starts with `main`.
    pub(crate) schemas: Vec<String>,
    pub(crate) relations: Vec<Relation>,
    /// Relations sorted by name.
    by_name: Vec<u32>,
    /// Their names, one after another in that order: reading them where they are takes longer
    /// than comparing them.
    names: String,
    /// Where each of those names ends.
    name_ends: Vec<u32>,
    pub(crate) functions: Vec<Function>,
    pub(crate) links: Vec<Link>,
    /// A column with each different name, sorted.
    pub(crate) column_names: Vec<ColumnName>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Relation {
    place: Place,
    pub(crate) schema: u32,
    /// Another one has the same name in a different schema.
    pub(crate) is_repeated: bool,
}

#[derive(Debug, Clone, Copy)]
enum Place {
    Table(u32),
    Opaque(u32),
}

#[derive(Debug)]
pub(crate) struct Function {
    pub(crate) name: String,
    pub(crate) arguments: String,
    pub(crate) returns: String,
    pub(crate) schema: u32,
    pub(crate) is_procedure: bool,
    /// How many share the name.
    pub(crate) versions: u32,
}

/// A foreign key between two relations.
#[derive(Debug)]
pub(crate) struct Link {
    pub(crate) from: u32,
    pub(crate) to: u32,
    pub(crate) name: String,
    /// Each column with the one it refers to.
    pub(crate) columns: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ColumnName {
    table: u32,
    column: u32,
    /// How many tables have it.
    pub(crate) tables: u32,
}

impl SchemaIndex {
    pub fn engine(&self) -> EngineKind {
        self.model.engine
    }

    pub fn model(&self) -> &Arc<SchemaModel> {
        &self.model
    }

    /// Approximate memory in bytes, without that of the model, which is shared.
    pub fn heap_size(&self) -> usize {
        let functions = self.functions.iter();
        let texts = functions.map(|f| f.name.len() + f.arguments.len() + f.returns.len());
        let links = self.links.iter().map(|link| {
            let columns = link.columns.iter().map(|(a, b)| a.len() + b.len());
            let pairs = link.columns.capacity() * size_of::<(String, String)>();
            link.name.len() + pairs + columns.sum::<usize>()
        });
        self.relations.capacity() * size_of::<Relation>()
            + self.by_name.capacity() * size_of::<u32>()
            + self.names.capacity()
            + self.name_ends.capacity() * size_of::<u32>()
            + self.functions.capacity() * size_of::<Function>()
            + self.links.capacity() * size_of::<Link>()
            + self.column_names.capacity() * size_of::<ColumnName>()
            + texts.sum::<usize>()
            + links.sum::<usize>()
    }

    pub(crate) fn name(&self, relation: u32) -> &QualifiedName {
        match self.relations[relation as usize].place {
            Place::Table(i) => &self.model.tables[i as usize].name,
            Place::Opaque(i) => &self.model.opaque[i as usize].name,
        }
    }

    pub(crate) fn kind(&self, relation: u32) -> (ProposalKind, &'static str) {
        let kind = self.opaque(relation).and_then(|o| relation_kind(&o.kind));
        kind.unwrap_or((ProposalKind::Table, "tabla"))
    }

    pub(crate) fn table_columns(&self, relation: u32) -> Option<&[Column]> {
        match self.relations[relation as usize].place {
            Place::Table(i) => Some(&self.model.tables[i as usize].columns),
            Place::Opaque(_) => None,
        }
    }

    pub(crate) fn opaque(&self, relation: u32) -> Option<&OpaqueObject> {
        match self.relations[relation as usize].place {
            Place::Table(_) => None,
            Place::Opaque(i) => Some(&self.model.opaque[i as usize]),
        }
    }

    pub(crate) fn column(&self, found: &ColumnName) -> (&str, &Column) {
        let table = &self.model.tables[found.table as usize];
        (&table.name.name, &table.columns[found.column as usize])
    }

    /// Each relation with its name and its position in alphabetical order.
    pub(crate) fn relations_by_name(&self) -> impl Iterator<Item = (u32, u32, &str)> + '_ {
        let mut start = 0;
        let ends = self.name_ends.iter().map(|&end| end as usize);
        let names = ends.map(move |end| &self.names[std::mem::replace(&mut start, end)..end]);
        let all = self.by_name.iter().zip(names).enumerate();
        all.map(|(i, (&relation, name))| (i as u32, relation, name))
    }

    /// Every relation with that name, whatever its schema.
    pub(crate) fn named(&self, name: &str) -> &[u32] {
        let order = |&i: &u32| self.order(&self.name(i).name, name);
        let start = self.by_name.partition_point(|i| order(i) == Ordering::Less);
        let same = &self.by_name[start..];
        &same[..same.partition_point(|i| order(i) == Ordering::Equal)]
    }

    /// The enum a column type refers to. The type may be qualified and quoted.
    pub(crate) fn enum_type(&self, native: &str) -> Option<&EnumType> {
        if self.model.enums.is_empty() {
            return None;
        }
        let text = Text::new(native, self.engine());
        let (path, end) = text.path(0)?;
        let (name, schema) = path.split_last()?;
        // An array of an enum is not that enum.
        let mut enums = self.model.enums.iter().filter(|_| end == text.len());
        enums.find(|e| {
            e.name.name == *name && schema.last().is_none_or(|schema| e.name.schema == *schema)
        })
    }

    fn order(&self, a: &str, b: &str) -> Ordering {
        match self.engine() {
            EngineKind::Postgres => a.cmp(b),
            EngineKind::Sqlite => {
                let lower = |s: &str| {
                    s.bytes()
                        .map(|b| b.to_ascii_lowercase())
                        .collect::<Vec<_>>()
                };
                match a.is_ascii() && b.is_ascii() {
                    true => {
                        let a = a.bytes().map(|b| b.to_ascii_lowercase());
                        a.cmp(b.bytes().map(|b| b.to_ascii_lowercase()))
                    }
                    false => lower(a).cmp(&lower(b)),
                }
            }
        }
    }
}

fn relation_kind(kind: &OpaqueKind) -> Option<(ProposalKind, &'static str)> {
    Some(match kind {
        OpaqueKind::Table | OpaqueKind::PartitionedTable => (ProposalKind::Table, "tabla"),
        OpaqueKind::Partition => (ProposalKind::Table, "partición"),
        OpaqueKind::ForeignTable => (ProposalKind::Table, "tabla externa"),
        OpaqueKind::VirtualTable => (ProposalKind::Table, "tabla virtual"),
        OpaqueKind::View => (ProposalKind::View, "vista"),
        OpaqueKind::MaterializedView => (ProposalKind::View, "vista materializada"),
        _ => return None,
    })
}
