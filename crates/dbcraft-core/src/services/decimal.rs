use std::cmp::Ordering;

const LIMB_DIGITS: usize = 9;
const LIMB: i64 = 1_000_000_000;
/// Longest shift accepted for `1e…` values: PostgreSQL does not store larger ones either.
const MAX_EXPONENT: i64 = 131_072;

/// A decimal number split in its digits, or one of the special values of PostgreSQL.
#[derive(Debug, Clone, Copy)]
enum Number<'a> {
    Finite {
        negative: bool,
        int: &'a str,
        frac: &'a str,
    },
    Infinity {
        negative: bool,
    },
    NaN,
}

fn parse(text: &str) -> Option<Number<'_>> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    match digits {
        "NaN" => return Some(Number::NaN),
        "Infinity" | "inf" => return Some(Number::Infinity { negative }),
        _ => {}
    }
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let valid = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    let any = !int.is_empty() || !frac.is_empty();
    (any && valid(int) && valid(frac)).then_some(Number::Finite {
        negative,
        int,
        frac,
    })
}

/// Rewrites `1.5e3` as `1500`. Other texts are returned as `None`.
fn expand_exponent(text: &str) -> Option<String> {
    let (mantissa, exponent) = text.split_once(['e', 'E'])?;
    let exponent: i64 = exponent.parse().ok()?;
    let Number::Finite {
        negative,
        int,
        frac,
    } = parse(mantissa)?
    else {
        return None;
    };
    if exponent.abs() > MAX_EXPONENT {
        return None;
    }
    let mut digits = format!("{int}{frac}");
    let mut point = int.len() as i64 + exponent;
    if point < 0 {
        digits.insert_str(0, &"0".repeat(point.unsigned_abs() as usize));
        point = 0;
    }
    let point = point as usize;
    if digits.len() < point {
        digits.push_str(&"0".repeat(point - digits.len()));
    }
    digits.insert(point, '.');
    Some(format!("{}{digits}", if negative { "-" } else { "" }))
}

/// Adds decimal numbers of any size without ever rounding.
///
/// The total is kept in groups of nine digits, each one with its own sign. Carrying is left
/// for the end, so adding a value only touches the groups it has.
#[derive(Debug, Clone, Default)]
pub struct ExactSum {
    /// From the least significant group.
    limbs: Vec<i64>,
    /// How many of them are after the decimal point.
    frac_limbs: usize,
    /// Most decimals seen in a value, so `1.50 + 2` is `3.50`.
    scale: usize,
    infinite: [bool; 2],
    nan: bool,
}

impl ExactSum {
    /// Returns false, leaving the total as it was, when `text` is not a number.
    pub fn add(&mut self, text: &str) -> bool {
        match parse(text) {
            Some(Number::Finite {
                negative,
                int,
                frac,
            }) => self.add_digits(negative, int, frac),
            Some(Number::Infinity { negative }) => self.infinite[usize::from(negative)] = true,
            Some(Number::NaN) => self.nan = true,
            None => return expand_exponent(text).is_some_and(|plain| self.add(&plain)),
        }
        true
    }

    fn add_digits(&mut self, negative: bool, int: &str, frac: &str) {
        self.scale = self.scale.max(frac.len());
        let needed = frac.len().div_ceil(LIMB_DIGITS);
        if needed > self.frac_limbs {
            let extra = needed - self.frac_limbs;
            self.limbs.splice(0..0, std::iter::repeat_n(0, extra));
            self.frac_limbs = needed;
        }
        let top = self.frac_limbs + int.len().div_ceil(LIMB_DIGITS);
        if self.limbs.len() < top {
            self.limbs.resize(top, 0);
        }
        let sign = if negative { -1 } else { 1 };
        for (idx, group) in frac.as_bytes().chunks(LIMB_DIGITS).enumerate() {
            let padding = 10i64.pow((LIMB_DIGITS - group.len()) as u32);
            self.limbs[self.frac_limbs - 1 - idx] += sign * digits(group) * padding;
        }
        for (idx, group) in int.as_bytes().rchunks(LIMB_DIGITS).enumerate() {
            self.limbs[self.frac_limbs + idx] += sign * digits(group);
        }
    }

    fn special(&self) -> Option<&'static str> {
        match (self.nan, self.infinite) {
            (true, _) | (_, [true, true]) => Some("NaN"),
            (_, [true, false]) => Some("Infinity"),
            (_, [false, true]) => Some("-Infinity"),
            _ => None,
        }
    }

    /// Sign and digits of the total multiplied by `10^scale`.
    fn digits(&self) -> (bool, String) {
        let carried = |sign: i64| {
            let mut carry = 0;
            let mut limbs: Vec<i64> = Vec::with_capacity(self.limbs.len() + 2);
            for limb in &self.limbs {
                let value = sign * limb + carry;
                limbs.push(value.rem_euclid(LIMB));
                carry = value.div_euclid(LIMB);
            }
            while carry > 0 {
                limbs.push(carry % LIMB);
                carry /= LIMB;
            }
            (limbs, carry < 0)
        };
        let (mut limbs, negative) = carried(1);
        if negative {
            limbs = carried(-1).0;
        }
        let mut text: String = limbs.iter().rev().map(|l| format!("{l:09}")).collect();
        text.truncate(text.len() - (self.frac_limbs * LIMB_DIGITS - self.scale));
        (negative, text)
    }

    pub fn total(&self) -> String {
        if let Some(special) = self.special() {
            return special.to_string();
        }
        let (negative, digits) = self.digits();
        format_scaled(negative, &digits, self.scale)
    }

    /// Total divided by `count`, rounded to six decimals more than the values have.
    pub fn average(&self, count: u64) -> Option<String> {
        const EXTRA: usize = 6;
        if count == 0 {
            return None;
        }
        if let Some(special) = self.special() {
            return Some(special.to_string());
        }
        let (negative, mut digits) = self.digits();
        digits.push_str(&"0".repeat(EXTRA));
        let count = u128::from(count);
        let mut rest = 0u128;
        // The leading zero leaves room for a carry when rounding up.
        let mut quotient = vec![b'0'];
        for digit in digits.bytes() {
            rest = rest * 10 + u128::from(digit - b'0');
            quotient.push(b'0' + (rest / count) as u8);
            rest %= count;
        }
        if rest * 2 >= count {
            for digit in quotient.iter_mut().rev() {
                if *digit == b'9' {
                    *digit = b'0';
                } else {
                    *digit += 1;
                    break;
                }
            }
        }
        let quotient: String = quotient.into_iter().map(char::from).collect();
        let text = format_scaled(negative, &quotient, self.scale + EXTRA);
        Some(text.trim_end_matches('0').trim_end_matches('.').to_string())
    }
}

fn digits(group: &[u8]) -> i64 {
    group
        .iter()
        .fold(0, |acc, digit| acc * 10 + i64::from(digit - b'0'))
}

fn format_scaled(negative: bool, digits: &str, scale: usize) -> String {
    let padded = format!("{digits:0>width$}", width = scale + 1);
    let (int, frac) = padded.split_at(padded.len() - scale);
    let int = match int.trim_start_matches('0') {
        "" => "0",
        trimmed => trimmed,
    };
    let sign = if negative { "-" } else { "" };
    if frac.is_empty() {
        format!("{sign}{int}")
    } else {
        format!("{sign}{int}.{frac}")
    }
}

/// Orders two numbers by value, exactly. As in PostgreSQL, `NaN` is the greatest.
/// `None` when one of them is not a number.
pub fn compare_decimals(a: &str, b: &str) -> Option<Ordering> {
    if let (Some(a), Some(b)) = (parse(a), parse(b)) {
        return Some(compare(a, b));
    }
    let plain = |text: &str| match parse(text) {
        Some(_) => Some(text.to_string()),
        None => expand_exponent(text),
    };
    let (a, b) = (plain(a)?, plain(b)?);
    Some(compare(parse(&a)?, parse(&b)?))
}

fn compare(a: Number<'_>, b: Number<'_>) -> Ordering {
    let rank = |n: &Number<'_>| match n {
        Number::Infinity { negative: true } => 0,
        Number::Finite { .. } => 1,
        Number::Infinity { negative: false } => 2,
        Number::NaN => 3,
    };
    let (
        Number::Finite {
            negative: neg_a,
            int: int_a,
            frac: frac_a,
        },
        Number::Finite {
            negative: neg_b,
            int: int_b,
            frac: frac_b,
        },
    ) = (a, b)
    else {
        return rank(&a).cmp(&rank(&b));
    };
    let (int_a, int_b) = (int_a.trim_start_matches('0'), int_b.trim_start_matches('0'));
    let (frac_a, frac_b) = (frac_a.trim_end_matches('0'), frac_b.trim_end_matches('0'));
    let zero = |int: &str, frac: &str| int.is_empty() && frac.is_empty();
    // `-0` is the same as `0`.
    let neg_a = neg_a && !zero(int_a, frac_a);
    let neg_b = neg_b && !zero(int_b, frac_b);
    let magnitude = (int_a.len().cmp(&int_b.len()))
        .then_with(|| int_a.cmp(int_b))
        .then_with(|| frac_a.cmp(frac_b));
    match (neg_a, neg_b) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        (false, false) => magnitude,
        (true, true) => magnitude.reverse(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(values: &[&str]) -> ExactSum {
        let mut sum = ExactSum::default();
        for value in values {
            assert!(sum.add(value), "{value}");
        }
        sum
    }

    #[test]
    fn adds_what_floating_point_cannot() {
        for (values, total) in [
            (&["0.1", "0.2"][..], "0.3"),
            (&["9007199254740993", "0.01"], "9007199254740993.01"),
            (&["1.50", "2"], "3.50"),
            (&["-5", "2.25"], "-2.75"),
            (&["1000000000", "-1"], "999999999"),
            (
                &["0.0000000001", "999999999.9999999999"],
                "1000000000.0000000000",
            ),
            (&["1e3", "2.5E-2"], "1000.025"),
            (&["5", "-5"], "0"),
            (&["-0.5"], "-0.5"),
            (&[], "0"),
            (
                &["123456789012345678901234567890.12", "0.880"],
                "123456789012345678901234567891.000",
            ),
        ] {
            assert_eq!(sum(values).total(), total, "{values:?}");
        }
    }

    #[test]
    fn special_values_spread_to_the_total() {
        assert_eq!(sum(&["1", "NaN"]).total(), "NaN");
        assert_eq!(sum(&["1", "-Infinity"]).total(), "-Infinity");
        assert_eq!(sum(&["Infinity", "-Infinity"]).total(), "NaN");
        for bad in ["", "-", ".", "1,5", "abc", "1e", "1e999999999", "0x1"] {
            assert!(!ExactSum::default().add(bad), "{bad}");
        }
    }

    #[test]
    fn averages_are_rounded_only_at_the_end() {
        assert_eq!(sum(&["1", "2"]).average(2).unwrap(), "1.5");
        assert_eq!(sum(&["10", "10"]).average(2).unwrap(), "10");
        assert_eq!(sum(&["2"]).average(3).unwrap(), "0.666667");
        assert_eq!(sum(&["-2"]).average(3).unwrap(), "-0.666667");
        assert_eq!(sum(&["0.9999999"]).average(1).unwrap(), "0.9999999");
        assert_eq!(sum(&["1"]).average(0), None);
    }

    #[test]
    fn numbers_are_ordered_by_value_not_by_text() {
        use Ordering::*;
        for (a, b, expected) in [
            ("9", "10", Less),
            ("-9", "-10", Greater),
            ("1.50", "1.5", Equal),
            ("-0", "0.00", Equal),
            ("0.09", "0.1", Less),
            ("007", "7", Equal),
            ("Infinity", "99999999999999999999", Greater),
            ("NaN", "Infinity", Greater),
            ("1e2", "99", Greater),
        ] {
            assert_eq!(compare_decimals(a, b), Some(expected), "{a} {b}");
        }
        assert_eq!(compare_decimals("x", "1"), None);
    }
}
