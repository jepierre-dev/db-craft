use dbcraft_core::DbValue;
use tokio_postgres::types::Type;
use tokio_postgres::Column;

/// Wraps a query so that the server shortens each value before sending it: otherwise a single
/// huge cell would have to be received whole. Every column arrives as text, exactly as
/// PostgreSQL writes it.
pub(crate) fn bounded_columns(columns: &[Column], sql: &str, max_bytes: usize) -> String {
    let names: Vec<_> = (0..columns.len()).map(|i| format!("c{i}")).collect();
    let values: Vec<_> = columns
        .iter()
        .zip(&names)
        .map(|(column, name)| {
            if *column.type_() == Type::BYTEA {
                // One more than what fits, to find out whether there was more.
                let bytes = max_bytes / 2 + 1;
                format!("pg_catalog.encode(pg_catalog.substr(q.{name}, 1, {bytes}), 'hex')")
            } else {
                format!(
                    "pg_catalog.left(q.{name}::pg_catalog.text, {})",
                    max_bytes + 1
                )
            }
        })
        .collect();
    // The line break closes a possible `--` comment at the end of the query.
    format!(
        "SELECT {} FROM ({sql}\n) AS q({})",
        values.join(", "),
        names.join(", ")
    )
}

/// Turns the text back into a value, with its size and whether something was left out.
pub(crate) fn read_cell(
    text: Option<&str>,
    column_type: &Type,
    max_bytes: usize,
) -> (DbValue, usize, bool) {
    let Some(text) = text else {
        return (DbValue::Null, 4, false);
    };
    let limit = if *column_type == Type::BYTEA {
        max_bytes / 2 * 2
    } else {
        max_bytes
    };
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = end < text.len();
    let text = &text[..end];
    (typed(text, column_type, cut), text.len(), cut)
}

fn typed(text: &str, column_type: &Type, cut: bool) -> DbValue {
    let own = || text.to_string();
    let parsed = match *column_type {
        Type::BOOL => match text {
            "true" => Some(DbValue::Bool(true)),
            "false" => Some(DbValue::Bool(false)),
            _ => None,
        },
        Type::INT2 | Type::INT4 | Type::INT8 | Type::OID => text.parse().ok().map(DbValue::Int),
        Type::FLOAT4 | Type::FLOAT8 => text.parse().ok().map(DbValue::Float),
        Type::NUMERIC => Some(DbValue::Decimal(own())),
        Type::JSON | Type::JSONB if !cut => Some(DbValue::Json(own())),
        Type::BYTEA => Some(DbValue::Text(format!("0x{text}"))),
        _ => None,
    };
    parsed.unwrap_or_else(|| DbValue::Text(own()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_keep_their_type_and_precision() {
        for (text, column_type, expected) in [
            ("true", Type::BOOL, DbValue::Bool(true)),
            ("-7", Type::INT8, DbValue::Int(-7)),
            ("1.10", Type::NUMERIC, DbValue::Decimal("1.10".into())),
            ("0ff0", Type::BYTEA, DbValue::Text("0x0ff0".into())),
            ("{1,2}", Type::INT4_ARRAY, DbValue::Text("{1,2}".into())),
        ] {
            assert_eq!(read_cell(Some(text), &column_type, 100).0, expected);
        }
        assert_eq!(read_cell(None, &Type::TEXT, 100).0, DbValue::Null);
    }

    #[test]
    fn long_values_are_cut_between_characters() {
        let (value, size, cut) = read_cell(Some("añoñ"), &Type::TEXT, 5);
        assert_eq!(value, DbValue::Text("año".into()));
        assert_eq!((size, cut), (4, true));
        assert!(!read_cell(Some("añoñ"), &Type::TEXT, 6).2);
        assert_eq!(
            read_cell(Some("aabbcc"), &Type::BYTEA, 5).0,
            DbValue::Text("0xaabb".into())
        );
    }
}
