use dbcraft_core::services::sql_lexer::{tokens, Token};
use dbcraft_core::EngineKind;

/// Where the statements of a text end, so that the next version of that text does not have to be
/// read again from the start. Keep one for each text that is being written, and nothing else is
/// needed: it finds out by itself what is still true.
#[derive(Debug, Default)]
pub struct Statements {
    /// The one they were read for: where a statement ends depends on it.
    engine: Option<EngineKind>,
    /// The text up to the last known end.
    text: String,
    /// Position after each `;`.
    ends: Vec<usize>,
}

impl Statements {
    /// The tokens of the statement around `cursor`, and where the previous one ends. It does not
    /// read further than it needs.
    pub(crate) fn around(
        &mut self,
        sql: &str,
        cursor: usize,
        engine: EngineKind,
    ) -> (Vec<Token>, usize) {
        if self.engine.replace(engine) != Some(engine) {
            self.forget_from(0);
        }
        self.forget_from(common_length(&self.text, sql));
        let known = self.ends.partition_point(|&end| end <= cursor);
        let mut before = known.checked_sub(1).map_or(0, |i| self.ends[i]);
        let is_last = known == self.ends.len();
        let mut found = Vec::new();
        for token in tokens(&sql[before..], engine) {
            let token = Token {
                start: token.start + before,
                end: token.end + before,
                ..token
            };
            match token.is_symbol(sql, ";") {
                false => found.push(token),
                true if token.end <= cursor => {
                    found.clear();
                    self.ends.push(token.end);
                }
                true => break,
            }
        }
        if is_last {
            before = self.ends.last().copied().unwrap_or(0);
            self.text.push_str(&sql[self.text.len()..before]);
        }
        (found, before)
    }

    /// What a `;` means only depends on what goes before it, so those before the first
    /// difference are still the end of something.
    fn forget_from(&mut self, position: usize) {
        let known = self.ends.partition_point(|&end| end <= position);
        self.ends.truncate(known);
        self.text.truncate(self.ends.last().copied().unwrap_or(0));
    }

    /// Approximate memory in bytes.
    pub fn heap_size(&self) -> usize {
        self.text.capacity() + self.ends.capacity() * size_of::<usize>()
    }
}

/// Bytes at the start that are the same in both.
fn common_length(a: &str, b: &str) -> usize {
    const BLOCK: usize = 4096;
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let blocks = a.chunks(BLOCK).zip(b.chunks(BLOCK));
    let same = blocks.take_while(|(a, b)| a == b).count() * BLOCK;
    let start = same.min(a.len()).min(b.len());
    let rest = a[start..].iter().zip(&b[start..]);
    start + rest.take_while(|(a, b)| a == b).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(sql: &str, found: &[Token]) -> String {
        let words: Vec<_> = found.iter().map(|t| t.text(sql)).collect();
        words.join(" ")
    }

    #[test]
    fn only_what_is_still_true_is_remembered() {
        let mut known = Statements::default();
        let sql = "a; b; c d; e";
        assert_eq!(
            texts(sql, &known.around(sql, 7, EngineKind::Postgres).0),
            "c d"
        );
        assert_eq!(known.ends, [2, 5]);
        // Going back does not forget what comes later.
        assert_eq!(
            texts(sql, &known.around(sql, 1, EngineKind::Postgres).0),
            "a"
        );
        assert_eq!(known.ends, [2, 5]);
        assert_eq!(
            texts(sql, &known.around(sql, sql.len(), EngineKind::Postgres).0),
            "e"
        );
        assert_eq!(known.ends, [2, 5, 10]);

        let sql = "a; 'b; c d; e";
        assert_eq!(
            texts(sql, &known.around(sql, sql.len(), EngineKind::Postgres).0),
            "'b; c d; e"
        );
        assert_eq!(
            (known.ends.as_slice(), known.text.as_str()),
            ([2].as_slice(), "a;")
        );
        let sql = "";
        assert_eq!(known.around(sql, 0, EngineKind::Postgres), (Vec::new(), 0));
    }

    #[test]
    fn another_engine_reads_the_text_again() {
        let mut known = Statements::default();
        let sql = "a -- x\r; b";
        let end = sql.len();
        assert_eq!(
            texts(sql, &known.around(sql, end, EngineKind::Postgres).0),
            "b"
        );
        assert_eq!(
            texts(sql, &known.around(sql, end, EngineKind::Sqlite).0),
            "a"
        );
        assert_eq!(
            texts(sql, &known.around(sql, end, EngineKind::Postgres).0),
            "b"
        );
    }

    #[test]
    fn the_common_length_is_exact() {
        for size in [0, 1, 4095, 4096, 4097, 9000] {
            let a = "x".repeat(size);
            assert_eq!(common_length(&a, &a), size);
            assert_eq!(common_length(&a, &format!("{a}y")), size);
            assert_eq!(common_length(&format!("{a}zxx"), &format!("{a}yxx")), size);
        }
    }
}
