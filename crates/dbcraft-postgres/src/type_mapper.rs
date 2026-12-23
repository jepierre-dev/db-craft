use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use dbcraft_core::{DbError, DbValue, RowStoreBuilder};
use tokio_postgres::types::{FromSql, Type};
use tokio_postgres::Row;
use uuid::Uuid;

/// Lossless decoder for PostgreSQL binary `NUMERIC` values into decimal strings.
struct PgNumeric(String);

impl<'a> FromSql<'a> for PgNumeric {
    fn from_sql(
        _ty: &Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        if raw.len() < 8 {
            return Err("Invalid PostgreSQL NUMERIC payload".into());
        }
        let ndigits = u16::from_be_bytes([raw[0], raw[1]]) as usize;
        let weight = i16::from_be_bytes([raw[2], raw[3]]);
        let sign = u16::from_be_bytes([raw[4], raw[5]]);
        let dscale = u16::from_be_bytes([raw[6], raw[7]]) as usize;

        match sign {
            0xC000 => return Ok(Self("NaN".to_string())),
            0xD000 => return Ok(Self("Infinity".to_string())),
            0xF000 => return Ok(Self("-Infinity".to_string())),
            _ => {}
        }

        if raw.len() < 8 + ndigits * 2 {
            return Err("Truncated PostgreSQL NUMERIC digits".into());
        }

        let mut digits = Vec::with_capacity(ndigits);
        for i in 0..ndigits {
            let offset = 8 + i * 2;
            digits.push(u16::from_be_bytes([raw[offset], raw[offset + 1]]));
        }

        let mut out = String::new();
        if sign == 0x4000 {
            out.push('-');
        }

        if ndigits == 0 || weight < 0 {
            out.push('0');
        } else {
            let int_groups = (weight as usize) + 1;
            for idx in 0..int_groups {
                let d = digits.get(idx).copied().unwrap_or(0);
                if idx == 0 {
                    out.push_str(&d.to_string());
                } else {
                    out.push_str(&format!("{d:04}"));
                }
            }
        }

        if dscale > 0 {
            out.push('.');
            let mut frac = String::new();
            if weight < -1 {
                let leading_zero_groups = (-weight - 1) as usize;
                for _ in 0..leading_zero_groups {
                    frac.push_str("0000");
                }
            }
            let frac_start = if weight < 0 { 0 } else { (weight as usize) + 1 };
            for d in digits.iter().skip(frac_start) {
                frac.push_str(&format!("{d:04}"));
            }
            while frac.len() < dscale {
                frac.push('0');
            }
            frac.truncate(dscale);
            out.push_str(&frac);
        }

        Ok(Self(out))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::NUMERIC
    }
}

/// Fallback decoder for text-encoded or custom PostgreSQL types (e.g. enums, citext).
struct FallbackValue(DbValue);

impl<'a> FromSql<'a> for FallbackValue {
    fn from_sql(
        ty: &Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        if let Ok(s) = std::str::from_utf8(raw) {
            Ok(Self(DbValue::Text(s.to_string())))
        } else {
            Ok(Self(DbValue::Text(format!(
                "<{} ({} bytes)>",
                ty.name(),
                raw.len()
            ))))
        }
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

/// Adds a row to the store.
pub fn push_pg_row(builder: &mut RowStoreBuilder, row: &Row) -> Result<(), DbError> {
    for idx in 0..row.len() {
        builder.push((&map_pg_cell(row, idx)).into());
    }
    builder.end_row()
}

/// Maps a single PostgreSQL row cell to `DbValue` by inspecting its exact `Type` / OID.
fn map_pg_cell(row: &Row, idx: usize) -> DbValue {
    let ty = row.columns()[idx].type_();

    match *ty {
        Type::BOOL => row
            .try_get::<_, Option<bool>>(idx)
            .ok()
            .flatten()
            .map(DbValue::Bool)
            .unwrap_or(DbValue::Null),
        Type::INT2 => row
            .try_get::<_, Option<i16>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::Int(i64::from(v)))
            .unwrap_or(DbValue::Null),
        Type::INT4 => row
            .try_get::<_, Option<i32>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::Int(i64::from(v)))
            .unwrap_or(DbValue::Null),
        Type::INT8 => row
            .try_get::<_, Option<i64>>(idx)
            .ok()
            .flatten()
            .map(DbValue::Int)
            .unwrap_or(DbValue::Null),
        Type::FLOAT4 => row
            .try_get::<_, Option<f32>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::Float(f64::from(v)))
            .unwrap_or(DbValue::Null),
        Type::FLOAT8 => row
            .try_get::<_, Option<f64>>(idx)
            .ok()
            .flatten()
            .map(DbValue::Float)
            .unwrap_or(DbValue::Null),
        Type::NUMERIC => row
            .try_get::<_, Option<PgNumeric>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::Decimal(v.0))
            .unwrap_or(DbValue::Null),
        Type::JSON | Type::JSONB => row
            .try_get::<_, Option<serde_json::Value>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::Json(v.to_string()))
            .unwrap_or(DbValue::Null),
        Type::UUID => row
            .try_get::<_, Option<Uuid>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::Uuid(v.to_string()))
            .unwrap_or(DbValue::Null),
        Type::TIMESTAMP => row
            .try_get::<_, Option<NaiveDateTime>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::DateTime(v.to_string()))
            .unwrap_or(DbValue::Null),
        Type::TIMESTAMPTZ => row
            .try_get::<_, Option<DateTime<Utc>>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::DateTime(v.to_rfc3339()))
            .unwrap_or(DbValue::Null),
        Type::DATE => row
            .try_get::<_, Option<NaiveDate>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::DateTime(v.to_string()))
            .unwrap_or(DbValue::Null),
        Type::TIME => row
            .try_get::<_, Option<NaiveTime>>(idx)
            .ok()
            .flatten()
            .map(|v| DbValue::DateTime(v.to_string()))
            .unwrap_or(DbValue::Null),
        Type::BYTEA => row
            .try_get::<_, Option<Vec<u8>>>(idx)
            .ok()
            .flatten()
            .map(DbValue::Bytes)
            .unwrap_or(DbValue::Null),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => row
            .try_get::<_, Option<String>>(idx)
            .ok()
            .flatten()
            .map(DbValue::Text)
            .unwrap_or(DbValue::Null),
        Type::TEXT_ARRAY | Type::VARCHAR_ARRAY => row
            .try_get::<_, Option<Vec<Option<String>>>>(idx)
            .ok()
            .flatten()
            .map(|items| {
                DbValue::Array(
                    items
                        .into_iter()
                        .map(|s| s.map(DbValue::Text).unwrap_or(DbValue::Null))
                        .collect(),
                )
            })
            .unwrap_or(DbValue::Null),
        Type::INT4_ARRAY => row
            .try_get::<_, Option<Vec<Option<i32>>>>(idx)
            .ok()
            .flatten()
            .map(|items| {
                DbValue::Array(
                    items
                        .into_iter()
                        .map(|n| {
                            n.map(|v| DbValue::Int(i64::from(v)))
                                .unwrap_or(DbValue::Null)
                        })
                        .collect(),
                )
            })
            .unwrap_or(DbValue::Null),
        Type::INT8_ARRAY => row
            .try_get::<_, Option<Vec<Option<i64>>>>(idx)
            .ok()
            .flatten()
            .map(|items| {
                DbValue::Array(
                    items
                        .into_iter()
                        .map(|n| n.map(DbValue::Int).unwrap_or(DbValue::Null))
                        .collect(),
                )
            })
            .unwrap_or(DbValue::Null),
        _ => row
            .try_get::<_, Option<FallbackValue>>(idx)
            .ok()
            .flatten()
            .map(|v| v.0)
            .unwrap_or(DbValue::Null),
    }
}
