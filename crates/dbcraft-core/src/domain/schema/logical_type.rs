use serde::{Deserialize, Serialize};

use crate::domain::EngineKind;

/// Portable meaning of a column type. The exact type is always in `ColumnType::native`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogicalType {
    Boolean,
    SmallInt,
    Integer,
    BigInt,
    Decimal {
        precision: Option<u32>,
        scale: Option<u32>,
    },
    Real,
    Double,
    Char(Option<u32>),
    Varchar(Option<u32>),
    Text,
    Binary,
    Date,
    Time,
    Timestamp,
    TimestampTz,
    Interval,
    Uuid,
    Json,
    Enum,
    Array(Box<LogicalType>),
    /// No portable equivalent.
    Other,
}

impl LogicalType {
    /// Interprets a type as written in `engine`. User-defined types are `Other`.
    pub fn from_native(engine: EngineKind, native: &str) -> Self {
        let text = native.trim().to_ascii_lowercase();
        match engine {
            EngineKind::Postgres => from_postgres(&text),
            EngineKind::Sqlite => from_sqlite(&text),
        }
    }
}

fn from_postgres(text: &str) -> LogicalType {
    use LogicalType::*;
    if let Some(item) = text.strip_suffix("[]") {
        return Array(Box::new(from_postgres(item)));
    }
    let (base, args) = split_args(text);
    let first = args.first().copied();
    match base.as_str() {
        "boolean" | "bool" => Boolean,
        "smallint" | "int2" | "smallserial" => SmallInt,
        "integer" | "int" | "int4" | "serial" => Integer,
        "bigint" | "int8" | "bigserial" => BigInt,
        "numeric" | "decimal" => decimal(&args),
        "real" | "float4" => Real,
        "double precision" | "float8" => Double,
        "character" | "char" => Char(first),
        "character varying" | "varchar" => Varchar(first),
        "text" => Text,
        "bytea" => Binary,
        "date" => Date,
        "time" | "time without time zone" => Time,
        "timestamp" | "timestamp without time zone" => Timestamp,
        "timestamptz" | "timestamp with time zone" => TimestampTz,
        "uuid" => Uuid,
        "json" | "jsonb" => Json,
        other if other.starts_with("interval") => Interval,
        _ => Other,
    }
}

/// SQLite accepts any type name: known ones first, then its documented affinity rules.
fn from_sqlite(text: &str) -> LogicalType {
    use LogicalType::*;
    let (base, args) = split_args(text);
    let first = args.first().copied();
    match base.as_str() {
        "" | "any" => return Other,
        "boolean" | "bool" => return Boolean,
        "numeric" | "decimal" => return decimal(&args),
        "date" => return Date,
        "time" => return Time,
        "datetime" | "timestamp" => return Timestamp,
        "timestamptz" => return TimestampTz,
        "uuid" => return Uuid,
        "json" | "jsonb" => return Json,
        "char" | "character" | "nchar" => return Char(first),
        "varchar" | "nvarchar" | "character varying" => return Varchar(first),
        // Every SQLite integer takes up to 64 bits, whatever its declared name.
        _ if base.contains("int") => return BigInt,
        _ => {}
    }
    let has = |words: &[&str]| words.iter().any(|w| base.contains(w));
    if has(&["char", "clob", "text"]) {
        Text
    } else if has(&["blob"]) {
        Binary
    } else if has(&["real", "floa", "doub"]) {
        Double
    } else {
        Decimal {
            precision: None,
            scale: None,
        }
    }
}

fn decimal(args: &[u32]) -> LogicalType {
    LogicalType::Decimal {
        precision: args.first().copied(),
        scale: args.get(1).copied(),
    }
}

/// `timestamp(3) with time zone` -> (`timestamp with time zone`, [3])
fn split_args(text: &str) -> (String, Vec<u32>) {
    let Some((before, rest)) = text.split_once('(') else {
        return (text.to_string(), Vec::new());
    };
    let (args, after) = rest.split_once(')').unwrap_or((rest, ""));
    let base = format!("{} {}", before.trim(), after.trim());
    let args = args.split(',').filter_map(|a| a.trim().parse().ok());
    (base.trim().to_string(), args.collect())
}

#[cfg(test)]
mod tests {
    use super::LogicalType::*;
    use super::*;

    #[test]
    fn reads_postgres_types_with_modifiers() {
        for (native, expected) in [
            ("character varying(20)", Varchar(Some(20))),
            (
                "numeric(10,2)",
                Decimal {
                    precision: Some(10),
                    scale: Some(2),
                },
            ),
            ("timestamp(3) with time zone", TimestampTz),
            ("integer[]", Array(Box::new(Integer))),
            ("interval day to second", Interval),
            ("public.mood", Other),
        ] {
            assert_eq!(
                LogicalType::from_native(EngineKind::Postgres, native),
                expected,
                "{native}"
            );
        }
    }

    #[test]
    fn reads_whatever_sqlite_accepts_as_a_type() {
        for (native, expected) in [
            ("INTEGER", BigInt),
            ("UNSIGNED BIG INT", BigInt),
            ("NVARCHAR(100)", Varchar(Some(100))),
            ("LONGTEXT", Text),
            ("DOUBLE", Double),
            ("", Other),
            (
                "MONEY",
                Decimal {
                    precision: None,
                    scale: None,
                },
            ),
        ] {
            assert_eq!(
                LogicalType::from_native(EngineKind::Sqlite, native),
                expected,
                "{native}"
            );
        }
    }
}
