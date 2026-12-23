use std::collections::HashMap;

use dbcraft_core::domain::schema::{
    Column, ColumnType, EnumType, GeneratedColumn, Identity, IdentityKind, LogicalType, ObjectId,
    OpaqueKind, OpaqueObject, QualifiedName, SchemaModel,
};
use dbcraft_core::{EngineKind, TxState};
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, Error, IsolationLevel, Row};

use crate::schema_keys::{read_constraint, read_index, unvalidated_not_null};
use crate::schema_opaque_sql::{COMMENTS, OBJECTS, SETTINGS};
use crate::schema_relation::Relation;
use crate::schema_sql::{COLUMNS, CONSTRAINTS, ENUMS, INDEXES, ORIGIN, RELATIONS};

/// Reads the whole database in a single consistent snapshot, whatever is running meanwhile.
pub(crate) async fn read_schema(
    client: &mut Client,
    tx_state: TxState,
) -> Result<SchemaModel, Error> {
    if tx_state == TxState::Idle {
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        // The text of a view needs its tables. Without a limit, a change that somebody left
        // unconfirmed would keep this waiting forever.
        tx.batch_execute("SET LOCAL search_path = ''; SET LOCAL lock_timeout = '5s'")
            .await?;
        let rows = CatalogRows::fetch(tx.client()).await?;
        tx.commit().await?;
        return Ok(rows.into_model());
    }
    read_inside(client).await
}

/// Reads the schema as seen by the transaction that is already open.
pub(crate) async fn read_inside(client: &Client) -> Result<SchemaModel, Error> {
    // Whatever the transaction is for, a savepoint leaves both its state and `search_path` intact.
    client
        .batch_execute("SAVEPOINT dbcraft_read_schema; SET LOCAL search_path = ''")
        .await?;
    let rows = CatalogRows::fetch(client).await;
    client
        .batch_execute(
            "ROLLBACK TO SAVEPOINT dbcraft_read_schema; RELEASE SAVEPOINT dbcraft_read_schema",
        )
        .await?;
    rows.map(CatalogRows::into_model)
}

struct CatalogRows {
    origin: Vec<Row>,
    relations: Vec<Row>,
    columns: Vec<Row>,
    constraints: Vec<Row>,
    indexes: Vec<Row>,
    enums: Vec<Row>,
    opaque: [Vec<Row>; 3],
}

impl CatalogRows {
    async fn fetch(client: &Client) -> Result<Self, Error> {
        // Sent together, so that a distant server does not cost a round trip for each one.
        let query = |sql| client.query(sql, &[]);
        let (origin, relations, columns, constraints, indexes, enums, objects, settings, comments) = tokio::join!(
            query(ORIGIN),
            query(RELATIONS),
            query(COLUMNS),
            query(CONSTRAINTS),
            query(INDEXES),
            query(ENUMS),
            query(OBJECTS),
            query(SETTINGS),
            query(COMMENTS),
        );
        let results = [
            origin,
            relations,
            columns,
            constraints,
            indexes,
            enums,
            objects,
            settings,
            comments,
        ];
        let mut rows = Vec::with_capacity(results.len());
        let mut failure: Option<Error> = None;
        for result in results {
            match result {
                Ok(found) => rows.push(found),
                // One failure aborts the transaction and with it the rest: only the first
                // one explains what happened.
                Err(error) if error.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => {
                    failure.get_or_insert(error);
                }
                Err(error) => return Err(error),
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        let mut rows = rows.into_iter();
        let mut next = || rows.next().unwrap_or_default();
        Ok(Self {
            origin: next(),
            relations: next(),
            columns: next(),
            constraints: next(),
            indexes: next(),
            enums: next(),
            opaque: [next(), next(), next()],
        })
    }

    fn into_model(self) -> SchemaModel {
        let ids = Ids {
            origin: self.origin.first().and_then(|row| row.get(0)),
        };
        let mut model = SchemaModel::empty(EngineKind::Postgres);
        let mut relations: Vec<Relation> = self.relations.iter().map(Relation::read).collect();
        let positions: HashMap<u32, usize> = relations
            .iter()
            .enumerate()
            .map(|(i, r)| (r.oid, i))
            .collect();

        for row in &self.columns {
            if let Some(&i) = positions.get(&row.get::<_, u32>(0)) {
                let column = read_column(row, &relations[i], &ids);
                relations[i].columns.push(column);
            }
        }
        for row in &self.constraints {
            let Some(&i) = positions.get(&row.get::<_, u32>(1)) else {
                continue;
            };
            if let Some(name) = unvalidated_not_null(row) {
                let mut columns = relations[i].columns.iter_mut();
                if let Some(column) = columns.find(|c| c.name == name) {
                    column.nullable = true;
                }
            }
            read_constraint(row, &mut relations[i], &ids, &mut model.opaque);
        }
        for row in &self.indexes {
            let relation = positions
                .get(&row.get::<_, u32>(1))
                .map(|&i| &mut relations[i]);
            read_index(row, relation, &ids, &mut model.opaque);
        }
        model.enums = self.enums.iter().map(|r| read_enum(r, &ids)).collect();
        for row in self.opaque.iter().flatten() {
            model.opaque.push(read_opaque(row, &ids));
        }
        for relation in relations {
            relation.add_to(&mut model, &ids);
        }
        model
    }
}

/// Builds object ids from OIDs, or from names if the database could not be identified: OIDs of
/// unknown origin could match those of a completely different database.
pub(crate) struct Ids {
    origin: Option<String>,
}

impl Ids {
    pub(crate) fn id(&self, catalog_key: &str, name: &dyn std::fmt::Display) -> ObjectId {
        match &self.origin {
            Some(origin) => ObjectId::from_catalog(origin, catalog_key),
            None => ObjectId::from_name(&name.to_string()),
        }
    }
}

fn read_column(row: &Row, relation: &Relation, ids: &Ids) -> Column {
    let name: String = row.get(2);
    let native: String = row.get(3);
    let is_enum: bool = row.get(4);
    let not_null: bool = row.get(5);
    let identity: String = row.get(6);
    let generated: String = row.get(7);
    let expression: Option<String> = row.get(8);
    let options: Option<String> = row.get(11);
    let (default, generated) = if generated.is_empty() {
        (expression, None)
    } else {
        let stored = generated == "s";
        let generated = expression.map(|expression| GeneratedColumn { expression, stored });
        (None, generated)
    };
    Column {
        id: ids.id(
            &format!("rel{}.{}", relation.oid, row.get::<_, i16>(1)),
            &format!("{}/{name}", relation.name),
        ),
        column_type: ColumnType {
            logical: if is_enum {
                LogicalType::Enum
            } else {
                LogicalType::from_native(EngineKind::Postgres, &native)
            },
            native,
        },
        name,
        nullable: !not_null,
        default,
        identity: (!identity.is_empty()).then(|| Identity {
            kind: if identity == "a" {
                IdentityKind::Always
            } else {
                IdentityKind::ByDefault
            },
            options: options.filter(|o| !o.is_empty()),
        }),
        generated,
        collation: row.get(10),
        extra: None,
        comment: row.get(9),
    }
}

fn read_enum(row: &Row, ids: &Ids) -> EnumType {
    let name = QualifiedName::new(row.get::<_, String>(1), row.get::<_, String>(2));
    EnumType {
        id: ids.id(
            &format!("type{}", row.get::<_, u32>(0)),
            &format!("type:{name}"),
        ),
        name,
        values: row.get(3),
        comment: row.get(4),
    }
}

fn read_opaque(row: &Row, ids: &Ids) -> OpaqueObject {
    let kind: String = row.get(0);
    let name = QualifiedName::new(row.get::<_, String>(2), row.get::<_, String>(3));
    let parent: Option<String> = row.get(5);
    let parent = parent.map(|table| {
        QualifiedName::new(row.get::<_, Option<String>>(4).unwrap_or_default(), table)
    });
    let owner = parent.as_ref().map(|p| p.to_string()).unwrap_or_default();
    OpaqueObject {
        id: ids.id(&row.get::<_, String>(1), &format!("{kind}:{name}@{owner}")),
        kind: match kind.as_str() {
            "schema" => OpaqueKind::Schema,
            "extension" => OpaqueKind::Extension,
            "sequence" => OpaqueKind::Sequence,
            "type" if row.get::<_, Option<&str>>(6).is_some() => OpaqueKind::Type,
            "function" => OpaqueKind::Function,
            "aggregate" => OpaqueKind::Aggregate,
            "view" => OpaqueKind::View,
            "materialized view" => OpaqueKind::MaterializedView,
            "trigger" => OpaqueKind::Trigger,
            "rule" => OpaqueKind::Rule,
            "policy" => OpaqueKind::Policy,
            "statistics" => OpaqueKind::Statistics,
            "setting" => OpaqueKind::Setting,
            "comment" => OpaqueKind::Comment,
            _ => OpaqueKind::Other(kind),
        },
        name,
        parent,
        definition: row.get(6),
    }
}
