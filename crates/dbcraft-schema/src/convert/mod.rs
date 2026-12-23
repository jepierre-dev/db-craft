mod expression;
mod native_type;

pub(crate) use expression::without_casts;

use std::collections::HashSet;

use dbcraft_core::domain::schema::{
    Column, Constraint, ConstraintKind, EnumType, Identity, IdentityKind, IndexKey, LogicalType,
    ObjectId, QualifiedName, SchemaModel, Table,
};
use dbcraft_core::EngineKind;

use crate::diff::opaque_label;
use crate::sql_text::{default_schema, normalized, quote, quote_qualified, string_literal};
use expression::translate;
pub use native_type::native_type;

pub struct Conversion {
    pub model: SchemaModel,
    /// Everything that could not be carried over, in Spanish and ready to be shown.
    pub warnings: Vec<String>,
}

/// Expresses a schema in another engine. What has no equivalent is left out with a warning.
pub fn convert(model: &SchemaModel, target: EngineKind) -> Conversion {
    if model.engine == target {
        return Conversion {
            model: model.clone(),
            warnings: Vec::new(),
        };
    }
    let mut converter = Converter {
        source: model.engine,
        target,
        enums: &model.enums,
        warnings: Vec::new(),
    };
    let mut tables: Vec<Table> = model.tables.iter().map(|t| converter.table(t)).collect();
    converter.warn_about_collisions(&mut tables);
    for object in &model.opaque {
        let message = format!(
            "No se convierte {} «{}»",
            opaque_label(&object.kind),
            object.name
        );
        converter.warnings.push(message);
    }
    Conversion {
        model: SchemaModel {
            engine: target,
            tables,
            enums: Vec::new(),
            opaque: Vec::new(),
        },
        warnings: converter.warnings,
    }
}

struct Converter<'a> {
    source: EngineKind,
    target: EngineKind,
    enums: &'a [EnumType],
    warnings: Vec<String>,
}

impl Converter<'_> {
    fn table_name(&self, name: &QualifiedName) -> QualifiedName {
        let keeps_schema =
            self.target == EngineKind::Postgres && name.schema != default_schema(self.source);
        let schema = if keeps_schema {
            name.schema.clone()
        } else {
            default_schema(self.target).to_string()
        };
        QualifiedName::new(schema, name.name.clone())
    }

    /// SQLite has no schemas, so `a.t` and `b.t` would become the same table.
    fn warn_about_collisions(&mut self, tables: &mut [Table]) {
        let mut seen = HashSet::new();
        for table in tables {
            if !seen.insert(table.name.clone()) {
                self.warnings.push(format!(
                    "Hay varias tablas «{}» en esquemas distintos: cambia el nombre de alguna",
                    table.name.name
                ));
            }
        }
    }

    fn table(&mut self, table: &Table) -> Table {
        let mut extra_checks = Vec::new();
        let columns = table
            .columns
            .iter()
            .map(|c| self.column(c, table, &mut extra_checks))
            .collect();
        let mut constraints: Vec<Constraint> = table
            .constraints
            .iter()
            .filter_map(|c| self.constraint(c, table))
            .collect();
        constraints.extend(extra_checks);

        let mut indexes = table.indexes.clone();
        indexes.retain_mut(|index| {
            let mut portable = index.method.is_none();
            for part in &mut index.parts {
                if let IndexKey::Expression(sql) = &mut part.key {
                    match translate(sql, self.target) {
                        Some(text) => *sql = text,
                        None => portable = false,
                    }
                }
            }
            if let Some(predicate) = &index.predicate {
                index.predicate = translate(predicate, self.target);
                portable &= index.predicate.is_some();
            }
            if !portable {
                let message = format!("El índice «{}» no tiene equivalente", index.name);
                self.warnings.push(message);
            } else if index.native.take().is_some() {
                let message = format!("El índice «{}» pierde opciones", index.name);
                self.warnings.push(message);
            }
            portable
        });
        let loses_comments = self.target == EngineKind::Sqlite
            && (table.comment.is_some() || table.columns.iter().any(|c| c.comment.is_some()));
        if loses_comments {
            let message = format!("SQLite no guarda los comentarios de «{}»", table.name);
            self.warnings.push(message);
        }
        Table {
            id: table.id.clone(),
            name: self.table_name(&table.name),
            columns,
            constraints,
            indexes,
            options: Vec::new(),
            comment: table.comment.clone().filter(|_| !loses_comments),
        }
    }

    fn column(&mut self, column: &Column, table: &Table, checks: &mut Vec<Constraint>) -> Column {
        let mut out = column.clone();
        let path = format!("{}.{}", table.name, column.name);
        let logical = &column.column_type.logical;
        out.column_type.native = native_type(logical, self.target).unwrap_or_else(|| {
            let native = &column.column_type.native;
            self.warnings
                .push(format!("«{path}»: el tipo «{native}» pasa a ser texto"));
            native_type(&LogicalType::Text, self.target).unwrap_or_default()
        });
        out.column_type.logical = LogicalType::from_native(self.target, &out.column_type.native);
        if let Some(check) = self.enum_check(column) {
            checks.push(check);
        }

        let is_row_key = table.primary_key() == Some(std::slice::from_ref(&column.name))
            && matches!(
                logical,
                LogicalType::SmallInt | LogicalType::Integer | LogicalType::BigInt
            );
        let is_serial = column
            .default
            .as_deref()
            .is_some_and(|d| d.starts_with("nextval("));
        out.identity = None;
        match self.target {
            // `INTEGER PRIMARY KEY` already numbers the rows.
            EngineKind::Sqlite if is_serial || column.identity.is_some() => {
                out.default = None;
                if !is_row_key {
                    let message = format!("«{path}» deja de numerarse sola");
                    self.warnings.push(message);
                }
            }
            EngineKind::Postgres if is_row_key && column.default.is_none() => {
                out.identity = Some(Identity {
                    kind: IdentityKind::ByDefault,
                    options: None,
                });
            }
            _ => out.default = self.default(column, &path),
        }
        if let Some(generated) = &mut out.generated {
            match translate(&generated.expression, self.target) {
                Some(expression) => generated.expression = expression,
                None => {
                    let message = format!("«{path}» deja de ser una columna calculada");
                    self.warnings.push(message);
                    out.generated = None;
                }
            }
        }
        if out.collation.take().is_some() {
            let message = format!("«{path}» pierde su orden de texto (COLLATE)");
            self.warnings.push(message);
        }
        out.extra = None;
        if self.target == EngineKind::Sqlite {
            out.comment = None;
        }
        out
    }

    fn default(&mut self, column: &Column, path: &str) -> Option<String> {
        let default = column.default.as_deref()?;
        if self.target == EngineKind::Postgres && column.column_type.logical == LogicalType::Boolean
        {
            match default {
                "0" => return Some("false".to_string()),
                "1" => return Some("true".to_string()),
                _ => {}
            }
        }
        let translated = translate(default, self.target);
        if translated.is_none() {
            let message = format!("«{path}» pierde su valor por defecto: {default}");
            self.warnings.push(message);
        }
        translated
    }

    /// Replaces a PostgreSQL enum with a list of accepted values.
    fn enum_check(&self, column: &Column) -> Option<Constraint> {
        if column.column_type.logical != LogicalType::Enum {
            return None;
        }
        let native = normalized(&column.column_type.native);
        let found = self
            .enums
            .iter()
            .find(|e| normalized(&quote_qualified(&e.name)) == native)?;
        let values = found.values.iter().map(|v| string_literal(v, self.target));
        let values: Vec<String> = values.collect();
        let expression = format!("{} IN ({})", quote(&column.name), values.join(", "));
        Some(Constraint {
            id: ObjectId::generate(),
            name: None,
            kind: ConstraintKind::Check { expression },
            native: None,
        })
    }

    fn constraint(&mut self, constraint: &Constraint, table: &Table) -> Option<Constraint> {
        let mut out = constraint.clone();
        let label = constraint.name.as_deref().unwrap_or("sin nombre");
        match &mut out.kind {
            ConstraintKind::ForeignKey(fk) => {
                fk.referenced_table = self.table_name(&fk.referenced_table);
            }
            ConstraintKind::Check { expression } => match translate(expression, self.target) {
                Some(text) => *expression = text,
                None => {
                    self.warnings.push(format!(
                        "La comprobación «{label}» de «{}» no tiene equivalente",
                        table.name
                    ));
                    return None;
                }
            },
            _ => {}
        }
        if out.native.take().is_some() {
            let message = format!(
                "La restricción «{label}» de «{}» pierde opciones",
                table.name
            );
            self.warnings.push(message);
        }
        Some(out)
    }
}
