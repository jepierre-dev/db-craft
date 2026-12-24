use dbcraft_core::domain::schema::LogicalType;
use dbcraft_core::EngineKind;

/// How `logical` is written in `engine`. `None` if there is no reasonable equivalent.
pub fn native_type(logical: &LogicalType, engine: EngineKind) -> Option<String> {
    match engine {
        EngineKind::Postgres => postgres(logical),
        EngineKind::Sqlite => sqlite(logical),
    }
}

fn postgres(logical: &LogicalType) -> Option<String> {
    use LogicalType::*;
    // Spelled like `format_type`, so that a converted model compares equal once it is read.
    Some(match logical {
        Boolean => "boolean".into(),
        SmallInt => "smallint".into(),
        Integer => "integer".into(),
        BigInt => "bigint".into(),
        Decimal { precision, scale } => match (precision, scale) {
            (Some(p), scale) => format!("numeric({p},{})", scale.unwrap_or(0)),
            (None, _) => "numeric".into(),
        },
        Real => "real".into(),
        Double => "double precision".into(),
        Char(length) => format!("character({})", length.unwrap_or(1)),
        Varchar(length) => with_length("character varying", *length),
        Text => "text".into(),
        Binary => "bytea".into(),
        Date => "date".into(),
        Time => "time without time zone".into(),
        Timestamp => "timestamp without time zone".into(),
        TimestampTz => "timestamp with time zone".into(),
        Interval => "interval".into(),
        Uuid => "uuid".into(),
        Json => "jsonb".into(),
        Array(item) => format!("{}[]", postgres(item)?),
        Enum | Other => return None,
    })
}

/// SQLite takes any name. These keep the meaning readable and give the right affinity.
fn sqlite(logical: &LogicalType) -> Option<String> {
    use LogicalType::*;
    Some(match logical {
        Boolean => "BOOLEAN".into(),
        SmallInt | Integer | BigInt => "INTEGER".into(),
        Decimal { precision, scale } => match (precision, scale) {
            (Some(p), Some(s)) => format!("NUMERIC({p},{s})"),
            (Some(p), None) => format!("NUMERIC({p})"),
            (None, _) => "NUMERIC".into(),
        },
        Real | Double => "REAL".into(),
        Char(length) => with_length("CHAR", *length),
        Varchar(length) => with_length("VARCHAR", *length),
        Text | Enum => "TEXT".into(),
        Binary => "BLOB".into(),
        Date => "DATE".into(),
        Time => "TIME".into(),
        Timestamp => "DATETIME".into(),
        TimestampTz => "TIMESTAMPTZ".into(),
        Uuid => "UUID".into(),
        Json => "JSON".into(),
        Interval | Array(_) | Other => return None,
    })
}

fn with_length(name: &str, length: Option<u32>) -> String {
    length.map_or(name.to_string(), |n| format!("{name}({n})"))
}
