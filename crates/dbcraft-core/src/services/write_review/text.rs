use super::{RefusalReason, WriteRefusal, MAX_WRITE_BYTES};
use crate::domain::EngineKind;
use crate::services::parameters::find_parameters;
use crate::services::sql_lexer::{skip_block_comment, skip_line_comment, tokenize_for, Token};

/// What is refused wherever it is: text that a person could read in another way than the engine.
pub(super) fn check(sql: &str, engine: EngineKind) -> Result<(), WriteRefusal> {
    if sql.len() > MAX_WRITE_BYTES {
        return Err(RefusalReason::TooLong.into());
    }
    if sql.replace("\r\n", "\n").contains('\r') {
        return Err(RefusalReason::LoneCarriageReturn.into());
    }
    if sql
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return Err(RefusalReason::ControlCharacter.into());
    }
    let tokens = tokenize_for(sql, engine);
    if engine == EngineKind::Sqlite && has_nested_comment(sql, &tokens) {
        return Err(RefusalReason::NestedComment.into());
    }
    if has_parameter(sql, &tokens, engine) {
        return Err(RefusalReason::Parameter.into());
    }
    Ok(())
}

/// SQLite takes it as closed at the first `*/`, and whoever reads it may not.
fn has_nested_comment(sql: &str, tokens: &[Token]) -> bool {
    let starts = tokens.iter().map(|t| t.start).chain([sql.len()]);
    let ends = [0].into_iter().chain(tokens.iter().map(|t| t.end));
    ends.zip(starts).any(|(mut at, end)| {
        while let Some(found) = sql[at..end].find(['-', '/']) {
            let start = at + found;
            if sql[start..].starts_with("--") {
                at = skip_line_comment(sql.as_bytes(), start, EngineKind::Sqlite);
            } else {
                at = skip_block_comment(sql.as_bytes(), start, EngineKind::Sqlite);
                if sql[start + 2..at].contains("/*") {
                    return true;
                }
            }
        }
        false
    })
}

fn has_parameter(sql: &str, tokens: &[Token], engine: EngineKind) -> bool {
    match engine {
        // `?` and `@` are operators.
        EngineKind::Postgres => {
            let numbered = tokens.windows(2).any(|pair| {
                pair[0].is_symbol(sql, "$")
                    && pair[0].end == pair[1].start
                    && pair[1].text(sql).starts_with(|c: char| c.is_ascii_digit())
            });
            numbered || !find_parameters(sql, engine).is_empty()
        }
        // These symbols have no other use.
        EngineKind::Sqlite => tokens.iter().any(|t| {
            ["?", ":", "@", "$", "#"]
                .iter()
                .any(|s| t.is_symbol(sql, s))
        }),
    }
}
