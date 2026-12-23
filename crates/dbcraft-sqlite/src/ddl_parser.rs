use dbcraft_core::domain::schema::{
    Column, Index, IndexKey, IndexPart, ObjectId, QualifiedName, Table, TableOption,
};

use crate::column_parser::{parse_column, parse_table_constraint, starts_constraint};
use crate::ddl_tokens::{sqlite_tokens, Cursor};
use crate::introspection::quote_ident;

/// Reads the text SQLite stores for a table. Returns `None` if anything is not understood, so
/// that the table is kept as text instead of being described incorrectly.
pub(crate) fn parse_table(schema: &str, name: &str, sql: &str) -> Option<Table> {
    let tokens = sqlite_tokens(sql);
    let mut cursor = Cursor::new(sql, &tokens);
    if !cursor.eat("CREATE TABLE") {
        return None;
    }
    cursor.eat("IF NOT EXISTS");
    skip_name(&mut cursor)?;
    let body = cursor.group()?;

    let mut table = Table {
        id: ObjectId::from_name(&format!("{schema}.{name}")),
        name: QualifiedName::new(schema, name),
        columns: Vec::new(),
        constraints: Vec::new(),
        indexes: Vec::new(),
        options: parse_options(cursor)?,
        comment: None,
    };
    for mut item in body.split_commas() {
        if starts_constraint(&item) {
            // SQLite does not require commas between table constraints.
            while !item.is_empty() {
                parse_table_constraint(&mut item, &mut table)?;
            }
        } else {
            let column: Column = parse_column(&mut item, &mut table)?;
            table.columns.push(column);
        }
    }
    Some(table)
}

fn parse_options(cursor: Cursor) -> Option<Vec<TableOption>> {
    let mut options = Vec::new();
    if cursor.is_empty() {
        return Some(options);
    }
    for mut item in cursor.split_commas() {
        if item.eat("STRICT") {
            options.push(TableOption::Strict);
        } else if item.eat("WITHOUT ROWID") {
            options.push(TableOption::WithoutRowid);
        } else {
            return None;
        }
        if !item.is_empty() {
            return None;
        }
    }
    options.sort_by_key(|o| *o == TableOption::WithoutRowid);
    Some(options)
}

pub(crate) fn parse_index(schema: &str, name: &str, sql: &str) -> Option<Index> {
    let tokens = sqlite_tokens(sql);
    let mut cursor = Cursor::new(sql, &tokens);
    if !cursor.eat("CREATE") {
        return None;
    }
    let unique = cursor.eat("UNIQUE");
    if !cursor.eat("INDEX") {
        return None;
    }
    cursor.eat("IF NOT EXISTS");
    skip_name(&mut cursor)?;
    if !cursor.eat("ON") {
        return None;
    }
    cursor.name()?;
    let parts = cursor.group()?.split_commas();
    let parts = parts
        .into_iter()
        .map(parse_index_part)
        .collect::<Option<_>>()?;
    let predicate = if cursor.eat("WHERE") {
        Some(cursor.text().to_string())
    } else if cursor.is_empty() {
        None
    } else {
        return None;
    };
    Some(Index {
        id: ObjectId::from_name(&format!("{schema}.index:{name}")),
        name: name.to_string(),
        unique,
        parts,
        predicate,
        method: None,
        native: None,
    })
}

/// `COLLATE` stays inside an expression: it changes what the index is useful for.
fn parse_index_part(part: Cursor) -> Option<IndexPart> {
    let mut ahead = part;
    if let Some(name) = ahead.name() {
        let descending = ahead.eat("DESC");
        if !descending {
            ahead.eat("ASC");
        }
        if ahead.is_empty() {
            return Some(IndexPart {
                key: IndexKey::Column(name),
                descending,
            });
        }
    }
    let mut text = part.text();
    let mut descending = false;
    for (suffix, is_descending) in [(" DESC", true), (" ASC", false)] {
        let cut = text.len().saturating_sub(suffix.len());
        if text
            .get(cut..)
            .is_some_and(|end| end.eq_ignore_ascii_case(suffix))
        {
            text = text[..cut].trim_end();
            descending = is_descending;
            break;
        }
    }
    (!text.is_empty()).then(|| IndexPart {
        key: IndexKey::Expression(text.to_string()),
        descending,
    })
}

/// Skips `name` or `schema.name`.
fn skip_name(cursor: &mut Cursor) -> Option<()> {
    cursor.name()?;
    if cursor.eat_symbol(".") {
        cursor.name()?;
    }
    Some(())
}

/// SQLite drops the database name from the text it stores. Without it, an object of an attached
/// database would be recreated in `main`.
pub(crate) fn qualify_definition(sql: &str, schema: &str) -> String {
    let unchanged = sql.trim().trim_end_matches(';').to_string();
    if schema == "main" {
        return unchanged;
    }
    let tokens = sqlite_tokens(sql);
    let mut cursor = Cursor::new(sql, &tokens);
    cursor.eat("CREATE");
    cursor.eat("UNIQUE");
    cursor.eat("VIRTUAL");
    for kind in ["TABLE", "VIEW", "TRIGGER", "INDEX"] {
        if cursor.eat(kind) {
            cursor.eat("IF NOT EXISTS");
            let (before, after) = unchanged.split_at(cursor.position());
            return format!("{before}{}.{after}", quote_ident(schema));
        }
    }
    unchanged
}
