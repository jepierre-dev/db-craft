use std::collections::{BTreeMap, HashSet};

use dbcraft_core::domain::schema::OpaqueKind;

use dbcraft_schema_diagram::{match_tables, DiagramSource, TableKey, UndrawnKind};

pub const MAX_LEVELS: usize = 3;

/// Part of the database that a diagram shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagramView {
    All,
    Schema(String),
    /// A table and the ones up to `levels` relations away.
    Around {
        table: TableKey,
        levels: usize,
    },
}

impl DiagramView {
    pub fn around(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self::Around {
            table: TableKey {
                id: String::new(),
                schema: schema.into(),
                name: name.into(),
            },
            levels: 1,
        }
    }

    /// Tables of the view, ascending. `None` if the table it is about is not drawn.
    pub fn tables(&self, source: &DiagramSource) -> Option<Vec<usize>> {
        Some(match self {
            Self::All => (0..source.keys.len()).collect(),
            Self::Schema(schema) => (0..source.keys.len())
                .filter(|&i| source.keys[i].schema == *schema)
                .collect(),
            Self::Around { table, levels } => source.graph.around(find(source, table)?, *levels),
        })
    }

    /// The same view with the current name and identity of its table.
    pub fn refreshed(self, source: &DiagramSource) -> Self {
        match self {
            Self::Around { table, levels } => Self::Around {
                table: find(source, &table).map_or(table, |i| source.keys[i].clone()),
                levels,
            },
            other => other,
        }
    }

    /// Name under which the positions of the view are kept.
    pub fn storage_key(&self, source: &DiagramSource) -> String {
        match (self, source.schemas.as_slice()) {
            // The whole database is the same drawing as its only schema.
            (Self::All, [(only, _)]) => format!("schema:{only}"),
            (Self::All, _) => "all".to_string(),
            (Self::Schema(schema), _) => format!("schema:{schema}"),
            (Self::Around { table, levels }, _) => format!("around:{levels}:{}", table.id),
        }
    }
}

fn find(source: &DiagramSource, table: &TableKey) -> Option<usize> {
    let wanted = [table.clone()];
    // Asked the other way around: which of the wanted tables, only one, is each of the source.
    let found = match_tables(&wanted, &source.keys);
    found.iter().position(Option::is_some)
}

/// What a view leaves out, ready to be shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LeftOut {
    pub total: usize,
    /// One line per kind of object, with some names.
    pub lines: Vec<String>,
    /// The same for what is part of another object: its comment, its owner...
    pub properties: Vec<String>,
    /// Relations with tables that exist but are not in this view.
    pub outside: usize,
}

const NAMES_PER_LINE: usize = 5;

impl LeftOut {
    pub fn of(source: &DiagramSource, view: &DiagramView, tables: &[usize]) -> Self {
        let mut schemas: HashSet<&str> = tables
            .iter()
            .map(|&i| source.keys[i].schema.as_str())
            .collect();
        if let DiagramView::Schema(schema) = view {
            schemas.insert(schema);
        }
        let mut kinds: BTreeMap<&UndrawnKind, Vec<&str>> = BTreeMap::new();
        for undrawn in &source.undrawn {
            let elsewhere = *view != DiagramView::All
                && !undrawn.schema.is_empty()
                && !schemas.contains(undrawn.schema.as_str());
            if !elsewhere {
                kinds.entry(&undrawn.kind).or_default().push(&undrawn.name);
            }
        }
        let (properties, objects): (Vec<_>, Vec<_>) =
            kinds.into_iter().partition(|(kind, _)| is_property(kind));
        let lines = |kinds: Vec<(&UndrawnKind, Vec<&str>)>| {
            let lines = kinds.into_iter().map(|(kind, names)| line(kind, &names));
            lines.collect()
        };
        let shown: HashSet<usize> = tables.iter().copied().collect();
        let relations = source.graph.relations.iter();
        Self {
            total: objects.iter().map(|(_, names)| names.len()).sum(),
            lines: lines(objects),
            properties: lines(properties),
            outside: relations
                .filter(|r| shown.contains(&r.source) != shown.contains(&r.target))
                .count(),
        }
    }
}

fn is_property(kind: &UndrawnKind) -> bool {
    use OpaqueKind::{Comment, PartitionAttachment, Setting};
    matches!(
        kind,
        UndrawnKind::Object(Comment | PartitionAttachment | Setting)
    )
}

fn line(kind: &UndrawnKind, names: &[&str]) -> String {
    let mut text = format!("{} {}", names.len(), kind_label(kind, names.len()));
    let listed = names[..names.len().min(NAMES_PER_LINE)].join(", ");
    if !listed.is_empty() {
        text.push_str(": ");
        text.push_str(&listed);
    }
    if names.len() > NAMES_PER_LINE {
        text.push_str("...");
    }
    text
}

fn kind_label(kind: &UndrawnKind, count: usize) -> String {
    let (one, many) = match kind {
        UndrawnKind::Relation => (
            "relación con una tabla que no se dibuja",
            "relaciones con tablas que no se dibujan",
        ),
        UndrawnKind::Enum => ("tipo enumerado", "tipos enumerados"),
        UndrawnKind::Object(kind) => match kind {
            OpaqueKind::Schema => ("esquema sin tablas", "esquemas sin tablas"),
            OpaqueKind::Extension => ("extensión", "extensiones"),
            OpaqueKind::Other(name) => return format!("de tipo «{name}»"),
            OpaqueKind::Sequence => ("secuencia", "secuencias"),
            OpaqueKind::Type => ("tipo", "tipos"),
            OpaqueKind::Function => ("función", "funciones"),
            OpaqueKind::Aggregate => ("función de agregado", "funciones de agregado"),
            OpaqueKind::Table => (
                "tabla con opciones especiales",
                "tablas con opciones especiales",
            ),
            OpaqueKind::PartitionedTable => ("tabla particionada", "tablas particionadas"),
            OpaqueKind::Partition => ("partición", "particiones"),
            OpaqueKind::ForeignTable => ("tabla externa", "tablas externas"),
            OpaqueKind::VirtualTable => ("tabla virtual", "tablas virtuales"),
            OpaqueKind::View => ("vista", "vistas"),
            OpaqueKind::MaterializedView => ("vista materializada", "vistas materializadas"),
            OpaqueKind::Constraint => ("restricción", "restricciones"),
            OpaqueKind::PartitionAttachment => ("rango de partición", "rangos de partición"),
            OpaqueKind::Index => ("índice especial", "índices especiales"),
            OpaqueKind::ForeignKey => ("clave foránea especial", "claves foráneas especiales"),
            OpaqueKind::Statistics => ("grupo de estadísticas", "grupos de estadísticas"),
            OpaqueKind::Rule => ("regla", "reglas"),
            OpaqueKind::Trigger => ("trigger", "triggers"),
            OpaqueKind::Policy => ("política de acceso", "políticas de acceso"),
            OpaqueKind::Setting => ("ajuste", "ajustes"),
            OpaqueKind::Comment => ("comentario", "comentarios"),
        },
    };
    if count == 1 { one } else { many }.to_string()
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
