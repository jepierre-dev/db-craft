use std::cmp::Ordering;

use crate::domain::{CellRef, DbError};
use crate::services::decimal::{compare_decimals, ExactSum};
use crate::services::selection::Selection;

/// What the status bar says about the selected cells. Every number is exact, as text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectionSummary {
    pub cells: usize,
    pub nulls: usize,
    /// How many of them are numbers: `sum` and `average` only consider those.
    pub numbers: u64,
    pub sum: Option<String>,
    pub average: Option<String>,
    pub min: Option<String>,
    pub max: Option<String>,
}

/// Counts, adds and compares the selected cells. May read from disk.
///
/// The minimum and maximum are those of the numbers or, without any, those of the dates or
/// texts if every value is of the same kind.
pub fn summarize(selection: &Selection) -> Result<SelectionSummary, DbError> {
    let mut summary = SelectionSummary::default();
    let mut sum = ExactSum::default();
    let mut numbers = Extremes::default();
    let mut texts = Extremes::default();
    let mut text_kind = None;
    let mut same_kind = true;
    let mut buffer = String::new();

    selection.each_row(|cells| {
        for cell in cells {
            summary.cells += 1;
            match cell {
                CellRef::Null => summary.nulls += 1,
                CellRef::Int(_) | CellRef::Float(_) | CellRef::Decimal(_) => {
                    buffer.clear();
                    let _ = cell.write_to(&mut buffer);
                    if sum.add(&buffer) {
                        summary.numbers += 1;
                        numbers.include(&buffer, |a, b| {
                            compare_decimals(a, b).unwrap_or(Ordering::Equal)
                        });
                    }
                }
                CellRef::Text(text) | CellRef::DateTime(text) => {
                    let kind = matches!(cell, CellRef::Text(_));
                    same_kind &= *text_kind.get_or_insert(kind) == kind;
                    texts.include(text, str::cmp);
                }
                _ => same_kind = false,
            }
        }
        Ok(())
    })?;

    let extremes = if summary.numbers > 0 {
        summary.sum = Some(sum.total());
        summary.average = sum.average(summary.numbers);
        numbers
    } else if same_kind {
        texts
    } else {
        Extremes::default()
    };
    (summary.min, summary.max) = (extremes.min, extremes.max);
    Ok(summary)
}

#[derive(Default)]
struct Extremes {
    min: Option<String>,
    max: Option<String>,
}

impl Extremes {
    fn include(&mut self, text: &str, compare: impl Fn(&str, &str) -> Ordering) {
        for (kept, wanted) in [
            (&mut self.min, Ordering::Less),
            (&mut self.max, Ordering::Greater),
        ] {
            if kept.as_ref().is_none_or(|k| compare(text, k) == wanted) {
                *kept = Some(text.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::DbValue;
    use crate::services::selection::{tests::selection, CellRange};

    fn summary(values: Vec<DbValue>) -> SelectionSummary {
        let range = CellRange {
            rows: 0..values.len(),
            cols: 0..1,
        };
        let rows = values.into_iter().map(|v| vec![v]).collect();
        summarize(&selection(rows, range)).unwrap()
    }

    fn dec(s: &str) -> DbValue {
        DbValue::Decimal(s.to_string())
    }

    #[test]
    fn numbers_of_any_type_are_added_exactly() {
        let s = summary(vec![
            dec("0.1"),
            DbValue::Float(0.2),
            DbValue::Int(9_007_199_254_740_993),
            DbValue::Null,
            DbValue::Text("x".to_string()),
        ]);
        assert_eq!((s.cells, s.nulls, s.numbers), (5, 1, 3));
        assert_eq!(s.sum.as_deref(), Some("9007199254740993.3"));
        assert_eq!(s.min.as_deref(), Some("0.1"));
        assert_eq!(s.max.as_deref(), Some("9007199254740993"));
    }

    #[test]
    fn dates_have_extremes_but_no_sum() {
        let date = |s: &str| DbValue::DateTime(s.to_string());
        let s = summary(vec![date("2024-02-01"), date("2023-12-31")]);
        assert_eq!(s.sum, None);
        assert_eq!(s.min.as_deref(), Some("2023-12-31"));
        assert_eq!(s.max.as_deref(), Some("2024-02-01"));
    }

    #[test]
    fn values_that_cannot_be_compared_have_no_extremes() {
        let s = summary(vec![DbValue::Text("a".to_string()), DbValue::Bool(true)]);
        assert_eq!((s.min, s.max, s.cells), (None, None, 2));
    }
}
