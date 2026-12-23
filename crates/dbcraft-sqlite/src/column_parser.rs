use dbcraft_core::domain::schema::{
    Column, ColumnType, Constraint, ConstraintKind, ForeignKey, GeneratedColumn, Identity,
    IdentityKind, LogicalType, ObjectId, QualifiedName, ReferentialAction, Table,
};
use dbcraft_core::EngineKind;

use crate::ddl_tokens::Cursor;

const COLUMN_CLAUSES: [&str; 11] = [
    "CONSTRAINT",
    "PRIMARY",
    "NOT",
    "NULL",
    "UNIQUE",
    "CHECK",
    "DEFAULT",
    "COLLATE",
    "REFERENCES",
    "GENERATED",
    "AS",
];

pub(crate) fn starts_constraint(item: &Cursor) -> bool {
    ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"]
        .iter()
        .any(|word| item.at_word(word))
}

/// Reads a column. Its keys and checks are added to `table` as table constraints.
pub(crate) fn parse_column(item: &mut Cursor, table: &mut Table) -> Option<Column> {
    let name = item.name()?;
    let native = parse_type(item)?;
    let mut column = Column {
        id: ObjectId::from_name(&format!("{}/{name}", table.name)),
        column_type: ColumnType {
            logical: LogicalType::from_native(EngineKind::Sqlite, &native),
            native,
        },
        name,
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        collation: None,
        extra: None,
        comment: None,
    };
    while !item.is_empty() {
        parse_column_clause(item, &mut column, table)?;
    }
    Some(column)
}

fn parse_type(item: &mut Cursor) -> Option<String> {
    let start = *item;
    while !item.is_empty() && !COLUMN_CLAUSES.iter().any(|w| item.at_word(w)) {
        if item.at_symbol("(") {
            item.group()?;
        } else {
            item.name()?;
        }
    }
    Some(item.text_since(&start).to_string())
}

fn parse_column_clause(item: &mut Cursor, column: &mut Column, table: &mut Table) -> Option<()> {
    let name = constraint_name(item)?;
    let start = *item;
    if item.eat("NOT NULL") {
        column.nullable = false;
        if skip_conflict_clause(item) {
            column.extra = Some(item.text_since(&start).to_string());
        }
    } else if item.eat("NULL") {
        skip_conflict_clause(item);
    } else if item.eat("DEFAULT") {
        column.default = Some(parse_default(item)?);
    } else if item.eat("COLLATE") {
        let before = *item;
        item.name()?;
        column.collation = Some(item.text_since(&before).to_string());
    } else if item.eat("GENERATED ALWAYS AS") || item.eat("AS") {
        let expression = item.group()?.text().to_string();
        let stored = item.eat("STORED");
        item.eat("VIRTUAL");
        column.generated = Some(GeneratedColumn { expression, stored });
    } else if item.eat("PRIMARY KEY") {
        item.eat("ASC");
        // `INTEGER PRIMARY KEY DESC` has a historical meaning no table constraint can express.
        if item.at_word("DESC") {
            return None;
        }
        let conflict = conflict_clause(item);
        if item.eat("AUTOINCREMENT") {
            // Only valid next to the column, where a conflict clause would be lost.
            if conflict.is_some() {
                return None;
            }
            column.identity = Some(Identity {
                kind: IdentityKind::AutoIncrement,
                options: None,
            });
        }
        let kind = ConstraintKind::PrimaryKey {
            columns: vec![column.name.clone()],
        };
        let native = conflict.map(|c| format!("PRIMARY KEY ({}) {c}", quoted(&column.name)));
        add_constraint(table, name, kind, native);
    } else if item.eat("UNIQUE") {
        let kind = ConstraintKind::Unique {
            columns: vec![column.name.clone()],
        };
        let native =
            conflict_clause(item).map(|c| format!("UNIQUE ({}) {c}", quoted(&column.name)));
        add_constraint(table, name, kind, native);
    } else if item.eat("CHECK") {
        parse_check(item, name, table)?;
    } else if item.at_word("REFERENCES") {
        parse_references(item, vec![column.name.clone()], name, table)?;
    } else {
        return None;
    }
    Some(())
}

pub(crate) fn parse_table_constraint(item: &mut Cursor, table: &mut Table) -> Option<()> {
    let name = constraint_name(item)?;
    let start = *item;
    let is_primary = item.eat("PRIMARY KEY");
    if is_primary || item.eat("UNIQUE") {
        let mut plain = true;
        let mut columns = Vec::new();
        for mut part in item.group()?.split_commas() {
            columns.push(part.name()?);
            plain &= part.is_empty() || part.eat("ASC") && part.is_empty();
        }
        plain &= !skip_conflict_clause(item);
        let native = (!plain).then(|| item.text_since(&start).to_string());
        let kind = if is_primary {
            ConstraintKind::PrimaryKey { columns }
        } else {
            ConstraintKind::Unique { columns }
        };
        add_constraint(table, name, kind, native);
    } else if item.eat("CHECK") {
        parse_check(item, name, table)?;
    } else if item.eat("FOREIGN KEY") {
        let columns = item.group()?.split_commas();
        let columns = columns.into_iter().map(|mut c| c.name());
        parse_references(item, columns.collect::<Option<_>>()?, name, table)?;
    } else {
        return None;
    }
    Some(())
}

fn parse_check(item: &mut Cursor, name: Option<String>, table: &mut Table) -> Option<()> {
    let expression = item.group()?.text().to_string();
    // SQLite accepts a conflict clause here but ignores it.
    skip_conflict_clause(item);
    add_constraint(table, name, ConstraintKind::Check { expression }, None);
    Some(())
}

fn parse_references(
    item: &mut Cursor,
    columns: Vec<String>,
    name: Option<String>,
    table: &mut Table,
) -> Option<()> {
    let start = *item;
    if !item.eat("REFERENCES") {
        return None;
    }
    let referenced_table = QualifiedName::new(table.name.schema.clone(), item.name()?);
    let referenced_columns = match item.group() {
        Some(group) => group
            .split_commas()
            .into_iter()
            .map(|mut c| c.name())
            .collect::<Option<_>>()?,
        None => Vec::new(),
    };
    let mut fk = ForeignKey {
        columns,
        referenced_table,
        referenced_columns,
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    };
    let mut plain = true;
    loop {
        if item.eat("ON DELETE") {
            fk.on_delete = parse_action(item)?;
        } else if item.eat("ON UPDATE") {
            fk.on_update = parse_action(item)?;
        } else if item.eat("MATCH") {
            item.name()?;
            plain = false;
        } else if item.eat("NOT DEFERRABLE") || item.eat("DEFERRABLE") {
            let _ = item.eat("INITIALLY DEFERRED") || item.eat("INITIALLY IMMEDIATE");
            plain = false;
        } else {
            break;
        }
    }
    let native = (!plain).then(|| {
        let own: Vec<_> = fk.columns.iter().map(|c| quoted(c)).collect();
        format!(
            "FOREIGN KEY ({}) {}",
            own.join(", "),
            item.text_since(&start)
        )
    });
    add_constraint(table, name, ConstraintKind::ForeignKey(fk), native);
    Some(())
}

fn parse_action(item: &mut Cursor) -> Option<ReferentialAction> {
    use ReferentialAction::*;
    [NoAction, Restrict, Cascade, SetNull, SetDefault]
        .into_iter()
        .find(|action| item.eat(action.sql()))
}

fn parse_default(item: &mut Cursor) -> Option<String> {
    let start = *item;
    if item.at_symbol("(") {
        item.group()?;
    } else {
        if !item.eat_symbol("-") {
            item.eat_symbol("+");
        }
        let literal = item.advance()?;
        if literal.eq_ignore_ascii_case("x") && item.position() == start.position() + 1 {
            item.advance()?; // X'0A'
        }
        // The shared lexer cuts `1.5` into three tokens.
        while item.at_symbol(".") {
            item.advance();
            item.advance();
        }
    }
    Some(item.text_since(&start).to_string())
}

fn constraint_name(item: &mut Cursor) -> Option<Option<String>> {
    if !item.eat("CONSTRAINT") {
        return Some(None);
    }
    item.name().map(Some)
}

fn conflict_clause<'a>(item: &mut Cursor<'a>) -> Option<&'a str> {
    let start = *item;
    if !item.eat("ON CONFLICT") {
        return None;
    }
    item.advance();
    Some(item.text_since(&start))
}

fn skip_conflict_clause(item: &mut Cursor) -> bool {
    conflict_clause(item).is_some()
}

fn quoted(name: &str) -> String {
    crate::introspection::quote_ident(name)
}

fn add_constraint(
    table: &mut Table,
    name: Option<String>,
    kind: ConstraintKind,
    native: Option<String>,
) {
    let local = match &name {
        Some(name) => name.clone(),
        None => format!("#{}", table.constraints.len()),
    };
    table.constraints.push(Constraint {
        id: ObjectId::from_name(&format!("{}!{local}", table.name)),
        name,
        kind,
        native,
    });
}
