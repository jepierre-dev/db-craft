use dbcraft_core::domain::schema::LogicalType;

use super::Risk;

/// What existing values suffer when a column changes its type.
pub(crate) fn type_change_risk(from: &LogicalType, to: &LogicalType) -> Risk {
    use LogicalType::*;
    // A type without a portable meaning may hold anything.
    if matches!(from, Other) || matches!(to, Other) {
        return Risk::Caution;
    }
    if from == to {
        return Risk::Safe;
    }
    match (from, to) {
        (SmallInt, Integer | BigInt) | (Integer, BigInt) | (Real, Double) => Risk::Safe,
        (SmallInt, Real | Double) | (Integer, Double) => Risk::Safe,
        (SmallInt | Integer | BigInt, Decimal { precision, scale }) => {
            let digits = precision.map(|p| p.saturating_sub(scale.unwrap_or(0)));
            let needed = match from {
                SmallInt => 5,
                Integer => 10,
                _ => 19,
            };
            safe_if(digits.is_none_or(|d| d >= needed), Risk::Caution)
        }
        (
            Decimal {
                precision: p1,
                scale: s1,
            },
            Decimal {
                precision: p2,
                scale: s2,
            },
        ) => decimal_risk((*p1, *s1), (*p2, *s2)),
        // Decimals beyond the new precision are rounded without any warning.
        (Decimal { .. } | Double, Real | SmallInt | Integer | BigInt) => Risk::Destructive,
        (Decimal { .. }, Double) => Risk::Destructive,
        (Real, SmallInt | Integer | BigInt) => Risk::Destructive,
        (BigInt | Integer, Real) | (BigInt, Double) => Risk::Destructive,
        (Varchar(a) | Char(a), Varchar(b)) => length_risk(*a, *b),
        (Char(a) | Varchar(a), Char(b)) => length_risk(*a, Some(b.unwrap_or(1))),
        (Text, Varchar(Some(_)) | Char(_)) => Risk::Destructive,
        (Text, Varchar(None)) => Risk::Safe,
        (Timestamp | TimestampTz, Date | Time) => Risk::Destructive,
        (Date, Timestamp) => Risk::Safe,
        // Any value can be written as text.
        (_, Text | Varchar(None)) => Risk::Safe,
        _ => Risk::Caution,
    }
}

fn safe_if(condition: bool, otherwise: Risk) -> Risk {
    if condition {
        Risk::Safe
    } else {
        otherwise
    }
}

fn length_risk(from: Option<u32>, to: Option<u32>) -> Risk {
    let fits = to.is_none_or(|to| from.is_some_and(|from| from <= to));
    safe_if(fits, Risk::Destructive)
}

fn decimal_risk(from: (Option<u32>, Option<u32>), to: (Option<u32>, Option<u32>)) -> Risk {
    let (Some(to_precision), to_scale) = (to.0, to.1.unwrap_or(0)) else {
        return Risk::Safe;
    };
    let (Some(from_precision), from_scale) = (from.0, from.1.unwrap_or(0)) else {
        return Risk::Destructive;
    };
    if to_scale < from_scale {
        return Risk::Destructive;
    }
    let fits = to_precision.saturating_sub(to_scale) >= from_precision.saturating_sub(from_scale);
    safe_if(fits, Risk::Caution)
}

#[cfg(test)]
mod tests {
    use super::*;
    use LogicalType::*;

    fn decimal(precision: u32, scale: u32) -> LogicalType {
        Decimal {
            precision: Some(precision),
            scale: Some(scale),
        }
    }

    #[test]
    fn rates_how_much_a_type_change_can_lose() {
        for (from, to, risk) in [
            (Integer, BigInt, Risk::Safe),
            (Varchar(Some(10)), Varchar(Some(20)), Risk::Safe),
            (Varchar(Some(20)), Varchar(Some(10)), Risk::Destructive),
            (Integer, Text, Risk::Safe),
            (Text, Integer, Risk::Caution),
            (BigInt, Integer, Risk::Caution),
            (decimal(10, 2), decimal(12, 2), Risk::Safe),
            (decimal(10, 2), decimal(10, 0), Risk::Destructive),
            (decimal(10, 2), decimal(10, 4), Risk::Caution),
            (TimestampTz, Date, Risk::Destructive),
            (Double, Integer, Risk::Destructive),
            (Other, Text, Risk::Caution),
        ] {
            assert_eq!(type_change_risk(&from, &to), risk, "{from:?} -> {to:?}");
        }
    }
}
