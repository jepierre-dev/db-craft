use super::{RefusalReason, WriteKind};
use crate::domain::EngineKind;
use crate::services::postgres_functions::forbidden_in_write;
use crate::services::sql_lexer::{tokenize_for, Token, TokenKind};
use crate::services::sql_safety::starts_statement;

type Answer = Result<WriteKind, RefusalReason>;

/// Words that can go between `CREATE` and what it creates.
const MODIFIERS: &[&str] = &[
    "OR",
    "REPLACE",
    "GLOBAL",
    "LOCAL",
    "TEMP",
    "TEMPORARY",
    "UNLOGGED",
    "UNIQUE",
    "RECURSIVE",
    "MATERIALIZED",
];
const ROWS: &[&str] = &["INSERT", "UPDATE", "DELETE", "MERGE"];

/// What the statement does, if it is one of those that a person can judge by reading it.
pub(super) fn kind(sql: &str, engine: EngineKind) -> Answer {
    let tokens = tokenize_for(sql, engine);
    let statement = Statement {
        sql,
        tokens: &tokens,
        engine,
    };
    if engine == EngineKind::Postgres && statement.has_escaped_name() {
        return Err(RefusalReason::EscapedName);
    }
    let kind = statement.kind()?;
    match engine {
        EngineKind::Postgres if statement.writes_system_table() => Err(RefusalReason::SystemTable),
        EngineKind::Postgres if forbidden_in_write(sql).is_some() => {
            Err(RefusalReason::ForbiddenFunction)
        }
        // It would end the transaction of DB Craft.
        EngineKind::Sqlite if statement.has(&["OR", "ROLLBACK"]) => Err(RefusalReason::Transaction),
        EngineKind::Sqlite if statement.has(&["CONFLICT", "ROLLBACK"]) => {
            Err(RefusalReason::Transaction)
        }
        _ => Ok(kind),
    }
}

struct Statement<'a> {
    sql: &'a str,
    tokens: &'a [Token],
    engine: EngineKind,
}

impl Statement<'_> {
    /// In uppercase. Empty for what is not a bare word.
    fn word(&self, i: usize) -> String {
        let token = self.tokens.get(i).filter(|t| t.kind == TokenKind::Word);
        token.map_or_else(String::new, |t| t.text(self.sql).to_ascii_uppercase())
    }

    fn is(&self, i: usize, word: &str) -> bool {
        self.tokens
            .get(i)
            .is_some_and(|t| t.is_word(self.sql, word))
    }

    /// Whether these words are written one after the other.
    fn has(&self, words: &[&str]) -> bool {
        (0..self.tokens.len()).any(|at| words.iter().enumerate().all(|(i, w)| self.is(at + i, w)))
    }

    fn only_postgres(&self, kind: WriteKind) -> Answer {
        match self.engine {
            EngineKind::Postgres => Ok(kind),
            EngineKind::Sqlite => Err(RefusalReason::NotInThisEngine),
        }
    }

    fn only_sqlite(&self, kind: WriteKind) -> Answer {
        match self.engine {
            EngineKind::Sqlite => Ok(kind),
            EngineKind::Postgres => Err(RefusalReason::NotInThisEngine),
        }
    }

    fn kind(&self) -> Answer {
        match self.word(0).as_str() {
            "INSERT" | "UPDATE" | "DELETE" => Ok(WriteKind::Rows),
            "MERGE" => self.only_postgres(WriteKind::Rows),
            "REPLACE" => self.only_sqlite(WriteKind::Rows),
            "TRUNCATE" => self.only_postgres(WriteKind::Truncate),
            "WITH" if self.writes().next().is_some() => Ok(WriteKind::Rows),
            "COMMENT" => self.only_postgres(WriteKind::Structure),
            "CREATE" | "ALTER" | "DROP" => self.structure(),
            "SELECT" | "WITH" | "VALUES" | "TABLE" | "SHOW" | "EXPLAIN" => {
                match self.has(&["INTO"]) {
                    true => Err(RefusalReason::NotAdmitted),
                    false => Err(RefusalReason::OnlyReads),
                }
            }
            "BEGIN" | "START" | "COMMIT" | "END" | "ROLLBACK" | "ABORT" | "SAVEPOINT"
            | "RELEASE" | "PREPARE" => Err(RefusalReason::Transaction),
            "VACUUM" | "CLUSTER" | "REINDEX" => Err(RefusalReason::OutsideTransaction),
            "SET" | "RESET" | "DISCARD" | "PRAGMA" => Err(RefusalReason::Settings),
            "COPY" | "ATTACH" | "DETACH" | "LOAD" => Err(RefusalReason::Files),
            "DO" | "CALL" | "EXECUTE" => Err(RefusalReason::RunsCode),
            "GRANT" | "REVOKE" | "REASSIGN" | "SECURITY" => Err(RefusalReason::Permissions),
            _ => Err(RefusalReason::NotAdmitted),
        }
    }

    fn structure(&self) -> Answer {
        if self.has(&["CONCURRENTLY"]) {
            return Err(RefusalReason::OutsideTransaction);
        }
        let mut at = 1;
        while MODIFIERS.iter().any(|w| self.is(at, w)) {
            at += 1;
        }
        match self.word(at).as_str() {
            "TABLE" | "INDEX" | "VIEW" => {}
            "SEQUENCE" | "TYPE" | "SCHEMA" => {
                self.only_postgres(WriteKind::Structure)?;
            }
            "DATABASE" | "TABLESPACE" | "SUBSCRIPTION" | "SYSTEM" => {
                return Err(RefusalReason::OutsideTransaction)
            }
            "FUNCTION" | "PROCEDURE" | "ROUTINE" | "AGGREGATE" | "TRIGGER" | "CONSTRAINT"
            | "EVENT" | "RULE" | "EXTENSION" | "LANGUAGE" | "TRUSTED" | "PROCEDURAL"
            | "VIRTUAL" => return Err(RefusalReason::RunsCode),
            "ROLE" | "USER" | "GROUP" | "POLICY" | "DEFAULT" | "OWNED" => {
                return Err(RefusalReason::Permissions)
            }
            _ => return Err(RefusalReason::NotAdmitted),
        }
        if (1..at).any(|i| self.is(i, "TEMP") || self.is(i, "TEMPORARY")) {
            return Err(RefusalReason::Temporary);
        }
        self.check_details(at)?;
        Ok(WriteKind::Structure)
    }

    /// Some statements about tables, types and schemas do more than their first words say.
    fn check_details(&self, object: usize) -> Result<(), RefusalReason> {
        if self.is(0, "ALTER") {
            if self.has(&["OWNER", "TO"]) || self.has(&["LEVEL", "SECURITY"]) {
                return Err(RefusalReason::Permissions);
            }
            let switches = ["ENABLE", "DISABLE", "ALWAYS", "REPLICA"];
            let code = ["TRIGGER", "RULE"];
            if switches
                .iter()
                .any(|s| code.iter().any(|c| self.has(&[s, c])))
            {
                return Err(RefusalReason::RunsCode);
            }
        }
        if self.is(0, "CREATE") {
            if self.engine == EngineKind::Postgres && self.may_write_inside() {
                return Err(RefusalReason::HiddenWrite);
            }
            if self.is_in_temporary_schema(object) {
                return Err(RefusalReason::Temporary);
            }
        }
        // `CREATE SCHEMA` can carry other statements inside, such as `GRANT` or `CREATE TRIGGER`.
        if self.is(0, "CREATE") && self.is(object, "SCHEMA") {
            if self.has(&["AUTHORIZATION"]) || self.has(&["GRANT"]) {
                return Err(RefusalReason::Permissions);
            }
            if (object + 1..self.tokens.len()).any(|i| self.is(i, "CREATE")) {
                return Err(RefusalReason::NotAdmitted);
            }
        }
        Ok(())
    }

    /// `CREATE TABLE … AS WITH x AS (DELETE …)`: rows that nobody would count. A `WITH` admits so
    /// many forms that any of these words is taken for a change, unless what is before it can only
    /// mean something else.
    fn may_write_inside(&self) -> bool {
        self.has(&["WITH"])
            && (1..self.tokens.len()).any(|i| {
                let is_lock = i > 1 && self.is(i - 1, "KEY") && self.is(i - 2, "NO");
                let is_other = self.is(i - 1, "ON") || self.is(i - 1, "FOR") || is_lock;
                ROWS.iter().any(|word| self.is(i, word)) && !is_other
            })
    }

    /// `CREATE TABLE pg_temp.t`.
    fn is_in_temporary_schema(&self, object: usize) -> bool {
        let mut at = object + 1;
        while ["IF", "NOT", "EXISTS"].iter().any(|w| self.is(at, w)) {
            at += 1;
        }
        let schema = match self.engine {
            EngineKind::Postgres => "pg_temp",
            EngineKind::Sqlite => "temp",
        };
        let is_dot = |t: &Token| t.is_symbol(self.sql, ".");
        self.tokens.get(at + 1).is_some_and(is_dot)
            && self.name(at).is_some_and(|name| name.starts_with(schema))
    }

    fn name(&self, i: usize) -> Option<String> {
        let token = self.tokens.get(i)?;
        let quotes = ['"', '`', '[', ']'];
        Some(match token.kind {
            TokenKind::Word => token.text(self.sql).to_ascii_lowercase(),
            _ => token.text(self.sql).trim_matches(quotes).to_string(),
        })
    }

    /// Where the statement writes rows: itself, or something inside its `WITH`.
    fn writes(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.tokens.len()).filter(|&i| {
            ROWS.iter().any(|w| self.is(i, w)) && starts_statement(self.sql, &self.tokens[..i])
        })
    }

    /// `U&"\0061"`: the name does not say which one it is.
    fn has_escaped_name(&self) -> bool {
        self.tokens.windows(3).any(|t| {
            t[0].is_word(self.sql, "U")
                && t[1].is_symbol(self.sql, "&")
                && t[2].kind == TokenKind::QuotedIdent
                && t[0].end == t[1].start
                && t[1].end == t[2].start
        })
    }

    /// A superuser can change roles and permissions by writing in the catalog.
    fn writes_system_table(&self) -> bool {
        self.writes().any(|write| {
            let mut at = write + 1;
            // `ONLY (name)` is valid too.
            let open = |i: usize| {
                self.tokens
                    .get(i)
                    .is_some_and(|t| t.is_symbol(self.sql, "("))
            };
            while open(at) || ["INTO", "FROM", "ONLY"].iter().any(|w| self.is(at, w)) {
                at += 1;
            }
            // Without a schema, the catalog is where it is looked for first.
            self.name(at)
                .is_some_and(|n| n.starts_with("pg_") || n == "information_schema")
        })
    }
}
