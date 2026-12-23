use crate::domain::{DbError, ObjectPath};
use crate::services::sql_lexer::{tokenize, TokenKind};
use crate::services::sql_literal::quote_identifier;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

/// Order and filter of the rows of a table, applied by the server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableQuery {
    /// What the user wrote after WHERE.
    pub filter: String,
    /// Columns by priority.
    pub sort: Vec<(String, SortDirection)>,
}

impl TableQuery {
    pub fn direction(&self, column: &str) -> Option<SortDirection> {
        let sorted = self.sort.iter().find(|(name, _)| name == column);
        sorted.map(|(_, direction)| *direction)
    }

    /// Goes through ascending, descending and no order. `add` keeps the other columns.
    pub fn cycle_sort(&mut self, column: &str, add: bool) {
        let next = match self.direction(column) {
            None => Some(SortDirection::Ascending),
            Some(SortDirection::Ascending) => Some(SortDirection::Descending),
            Some(SortDirection::Descending) => None,
        };
        if !add {
            self.sort.retain(|(name, _)| name == column);
        }
        let position = self.sort.iter().position(|(name, _)| name == column);
        match (position, next) {
            (Some(idx), Some(direction)) => self.sort[idx].1 = direction,
            (Some(idx), None) => {
                self.sort.remove(idx);
            }
            (None, Some(direction)) => self.sort.push((column.to_string(), direction)),
            (None, None) => {}
        }
    }
}

/// Builds the SELECT that lists a table. The filter is the user's own SQL, so it is only
/// checked for being a single condition: it can neither end the statement nor leave the
/// parentheses that surround it.
pub fn build_table_query(
    table: &ObjectPath,
    query: &TableQuery,
    quote: char,
) -> Result<String, DbError> {
    let mut sql = format!("SELECT * FROM {}", table.quoted(quote));
    let filter = query.filter.trim();
    if !filter.is_empty() {
        check_condition(filter)?;
        sql.push_str(&format!(" WHERE ({filter})"));
    }
    if !query.sort.is_empty() {
        let columns: Vec<String> = query
            .sort
            .iter()
            .map(|(name, direction)| {
                let order = match direction {
                    SortDirection::Ascending => "ASC",
                    SortDirection::Descending => "DESC",
                };
                format!("{} {order}", quote_identifier(name, quote))
            })
            .collect();
        sql.push_str(&format!(" ORDER BY {}", columns.join(", ")));
    }
    Ok(sql)
}

/// Engines disagree on a few details of comments and `$` quoting, and text that one takes for a
/// comment could be code for another. None of that is needed in a filter, so it is refused.
fn check_condition(filter: &str) -> Result<(), DbError> {
    let refuse = |reason: &str| Err(DbError::Query(format!("filtro no válido: {reason}")));
    let mut depth = 0i32;
    let mut previous_end = 0;
    for token in tokenize(filter) {
        if !filter[previous_end..token.start].trim().is_empty() {
            return refuse("no puede llevar comentarios.");
        }
        previous_end = token.end;
        let text = token.text(filter);
        match token.kind {
            TokenKind::Symbol if text == ";" => {
                return refuse("escribe solo una condición, sin «;».");
            }
            TokenKind::Symbol if text == "(" => depth += 1,
            TokenKind::Symbol if text == ")" => {
                depth -= 1;
                if depth < 0 {
                    return refuse("hay un paréntesis de cierre de más.");
                }
            }
            TokenKind::StringLiteral if text.starts_with('$') => {
                return refuse("usa comillas simples para los textos, no «$».");
            }
            TokenKind::StringLiteral | TokenKind::QuotedIdent if !is_closed(text) => {
                return refuse("falta cerrar unas comillas.");
            }
            _ => {}
        }
    }
    if !filter[previous_end..].trim().is_empty() {
        return refuse("no puede llevar comentarios.");
    }
    if depth > 0 {
        return refuse("falta cerrar un paréntesis.");
    }
    Ok(())
}

fn is_closed(literal: &str) -> bool {
    let open = literal.find(['\'', '"']).unwrap_or(0);
    let quote = &literal[open..=open];
    let body = &literal[open + 1..];
    // The lexer stops at the first quote that is not doubled, so an unterminated literal is
    // one that ends in the middle of its body.
    let Some(inner) = body.strip_suffix(quote) else {
        return false;
    };
    let escaped = open > 0;
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if escaped && c == '\\' {
            if chars.next().is_none() {
                return false;
            }
        } else if quote.starts_with(c) && chars.next_if_eq(&c).is_none() {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ObjectKind;

    fn build(filter: &str, sort: &[(&str, SortDirection)]) -> Result<String, DbError> {
        let table = ObjectPath::new(ObjectKind::Table, vec!["app".into(), "us\"ers".into()]);
        let query = TableQuery {
            filter: filter.to_string(),
            sort: sort.iter().map(|(c, d)| (c.to_string(), *d)).collect(),
        };
        build_table_query(&table, &query, '"')
    }

    #[test]
    fn orders_and_filters_in_a_single_statement() {
        assert_eq!(build(" ", &[]).unwrap(), r#"SELECT * FROM "app"."us""ers""#);
        let sort = [
            ("na\"me", SortDirection::Descending),
            ("id", SortDirection::Ascending),
        ];
        assert_eq!(
            build("a = 'x;)' OR b IN (1, 2)", &sort).unwrap(),
            r#"SELECT * FROM "app"."us""ers" WHERE (a = 'x;)' OR b IN (1, 2)) ORDER BY "na""me" DESC, "id" ASC"#
        );
    }

    #[test]
    fn a_filter_cannot_become_another_statement() {
        for filter in [
            "1=1; DROP TABLE t",
            "1=1) UNION SELECT * FROM secrets --",
            "1=1) OR (1=1",
            "1=1 -- comentario",
            "1=1 /* x */",
            "/* /* */ */ 1=1",
            "a = 'abierto",
            "a = 'abierto''",
            "\"a = 1",
            "(a = 1",
            "$a$; DROP TABLE t; $a$ = ''",
            r"a = E'\'",
        ] {
            assert!(build(filter, &[]).is_err(), "{filter}");
        }
        for filter in [
            "a = ''",
            "a = 'it''s'",
            r"a = E'it\'s'",
            "name LIKE '%--%'",
            "a - -1 > 0",
            "\"a;b\" = 1",
            "a = $1",
        ] {
            assert!(build(filter, &[]).is_ok(), "{filter}");
        }
    }

    #[test]
    fn clicking_a_column_cycles_its_order() {
        let mut query = TableQuery::default();
        query.cycle_sort("a", false);
        query.cycle_sort("b", true);
        query.cycle_sort("b", true);
        assert_eq!(query.direction("a"), Some(SortDirection::Ascending));
        assert_eq!(query.direction("b"), Some(SortDirection::Descending));
        query.cycle_sort("b", true);
        assert_eq!(query.sort.len(), 1);
        query.cycle_sort("c", false);
        assert_eq!(query.sort, [("c".to_string(), SortDirection::Ascending)]);
    }
}
