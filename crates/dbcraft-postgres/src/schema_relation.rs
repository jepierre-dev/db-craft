use dbcraft_core::domain::schema::{
    Column, Constraint, IdentityKind, Index, OpaqueKind, OpaqueObject, QualifiedName, SchemaModel,
    Table, TableOption,
};
use dbcraft_core::services::sql_literal::{quote_identifier, sql_literal};
use dbcraft_core::{DbValue, EngineKind};
use tokio_postgres::Row;

use crate::schema_reader::Ids;

/// A table of any kind while its parts are being collected.
pub(crate) struct Relation {
    pub(crate) oid: u32,
    pub(crate) name: QualifiedName,
    /// Name ready to be used in SQL.
    pub(crate) target: String,
    pub(crate) columns: Vec<Column>,
    pub(crate) constraints: Vec<Constraint>,
    pub(crate) indexes: Vec<Index>,
    kind: String,
    is_partition: bool,
    unlogged: bool,
    comment: Option<String>,
    partition_key: Option<String>,
    attachment: Option<String>,
    server: Option<String>,
}

impl Relation {
    pub(crate) fn read(row: &Row) -> Self {
        Self {
            oid: row.get(0),
            name: QualifiedName::new(row.get::<_, String>(1), row.get::<_, String>(2)),
            kind: row.get(3),
            is_partition: row.get(4),
            unlogged: row.get(5),
            comment: row.get(6),
            target: row.get(7),
            partition_key: row.get(8),
            attachment: row.get(9),
            server: row.get(10),
            columns: Vec::new(),
            constraints: Vec::new(),
            indexes: Vec::new(),
        }
    }

    pub(crate) fn is_modeled(&self) -> bool {
        self.kind == "r" && !self.is_partition
    }

    pub(crate) fn add_to(self, model: &mut SchemaModel, ids: &Ids) {
        // Composite types only need their columns read here to know they are not tables.
        if self.kind == "c" {
            return;
        }
        let id = ids.id(&format!("rel{}", self.oid), &self.name);
        if self.is_modeled() {
            model.tables.push(Table {
                id,
                name: self.name,
                columns: self.columns,
                constraints: self.constraints,
                indexes: self.indexes,
                options: self
                    .unlogged
                    .then_some(TableOption::Unlogged)
                    .into_iter()
                    .collect(),
                comment: self.comment,
            });
            return;
        }
        for (key, comment) in self.comments() {
            model.opaque.push(OpaqueObject {
                id: ids.id(&key, &format!("comment:{}:{key}", self.name)),
                kind: OpaqueKind::Comment,
                name: self.name.clone(),
                parent: Some(self.name.clone()),
                definition: Some(comment),
            });
        }
        if let Some(attachment) = &self.attachment {
            model.opaque.push(OpaqueObject {
                id: ids.id(
                    &format!("attach{}", self.oid),
                    &format!("attach:{}", self.name),
                ),
                kind: OpaqueKind::PartitionAttachment,
                name: self.name.clone(),
                parent: Some(self.name.clone()),
                definition: Some(attachment.clone()),
            });
        }
        model.opaque.push(OpaqueObject {
            id,
            kind: match self.kind.as_str() {
                "f" => OpaqueKind::ForeignTable,
                _ if self.is_partition => OpaqueKind::Partition,
                _ => OpaqueKind::PartitionedTable,
            },
            definition: Some(self.create_statement()),
            name: self.name,
            parent: None,
        });
    }

    fn create_statement(&self) -> String {
        let columns: Vec<String> = self.columns.iter().map(|c| self.column_sql(c)).collect();
        let mut sql = format!(
            "CREATE {}TABLE {} (\n    {}\n)",
            match (self.kind.as_str(), self.unlogged) {
                ("f", _) => "FOREIGN ",
                (_, true) => "UNLOGGED ",
                _ => "",
            },
            self.target,
            columns.join(",\n    ")
        );
        if let Some(key) = &self.partition_key {
            sql.push_str(&format!(" PARTITION BY {key}"));
        }
        if let Some(server) = &self.server {
            sql.push_str(&format!(" {server}"));
        }
        sql
    }

    fn column_sql(&self, column: &Column) -> String {
        let mut sql = format!("{} {}", quote(&column.name), column.column_type.native);
        if let Some(collation) = &column.collation {
            sql.push_str(&format!(" COLLATE {collation}"));
        }
        if let Some(generated) = &column.generated {
            let mode = if generated.stored {
                "STORED"
            } else {
                "VIRTUAL"
            };
            sql.push_str(&format!(
                " GENERATED ALWAYS AS ({}) {mode}",
                generated.expression
            ));
        }
        // A partition takes the identity from its parent when it is attached.
        if let Some(identity) = column.identity.as_ref().filter(|_| !self.is_partition) {
            let mode = match identity.kind {
                IdentityKind::Always => "ALWAYS",
                _ => "BY DEFAULT",
            };
            sql.push_str(&format!(" GENERATED {mode} AS IDENTITY"));
            if let Some(options) = &identity.options {
                sql.push_str(&format!(" ({options})"));
            }
        }
        if let Some(default) = &column.default {
            sql.push_str(&format!(" DEFAULT {default}"));
        }
        if !column.nullable {
            sql.push_str(" NOT NULL");
        }
        sql
    }

    fn comments(&self) -> Vec<(String, String)> {
        let word = if self.kind == "f" {
            "FOREIGN TABLE"
        } else {
            "TABLE"
        };
        let literal = |text: &String| {
            let value = DbValue::Text(text.clone());
            sql_literal(&value, EngineKind::Postgres)
        };
        let own = self.comment.iter().map(|text| {
            let sql = format!("COMMENT ON {word} {} IS {}", self.target, literal(text));
            (format!("comment{}", self.oid), sql)
        });
        let columns = self.columns.iter().enumerate().filter_map(|(i, column)| {
            let text = literal(column.comment.as_ref()?);
            let name = quote(&column.name);
            let sql = format!("COMMENT ON COLUMN {}.{name} IS {text}", self.target);
            Some((format!("comment{}.{i}", self.oid), sql))
        });
        own.chain(columns).collect()
    }
}

pub(crate) fn quote(name: &str) -> String {
    quote_identifier(name, '"')
}
