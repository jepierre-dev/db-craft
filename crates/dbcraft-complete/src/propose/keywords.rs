use dbcraft_core::EngineKind;

use crate::context::Clause;

const JOINS: &[&str] = &[
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "RIGHT JOIN",
    "FULL JOIN",
    "CROSS JOIN",
];
const OPERATORS: &[&str] = &[
    "AND",
    "OR",
    "IS NULL",
    "IS NOT NULL",
    "IN",
    "NOT IN",
    "LIKE",
    "NOT LIKE",
    "BETWEEN",
    "IS DISTINCT FROM",
];
const TAIL: &[&str] = &["GROUP BY", "HAVING", "ORDER BY", "LIMIT", "OFFSET"];
const UNIONS: &[&str] = &["UNION", "UNION ALL", "INTERSECT", "EXCEPT"];

pub(super) const QUERY: &[&str] = &["SELECT", "WITH", "VALUES"];

/// What goes after a `WITH` list, and what `EXPLAIN` takes in PostgreSQL.
pub(super) fn after_with(engine: EngineKind) -> impl Iterator<Item = &'static str> {
    let words = ["SELECT", "INSERT INTO", "UPDATE", "DELETE FROM", "VALUES"];
    let merge = (engine == EngineKind::Postgres).then_some("MERGE INTO");
    words.into_iter().chain(merge)
}

pub(super) const OPERAND: &[&str] = &["CASE", "NOT", "NULL", "TRUE", "FALSE", "EXISTS", "CAST"];

pub(super) fn statement(engine: EngineKind) -> impl Iterator<Item = &'static str> {
    let own: &[&str] = match engine {
        EngineKind::Postgres => &[
            "MERGE INTO",
            "CALL",
            "TRUNCATE",
            "SET",
            "SHOW",
            "COMMENT ON",
            "GRANT",
            "REVOKE",
            "REFRESH MATERIALIZED VIEW",
            "COPY",
            "DO",
        ],
        EngineKind::Sqlite => &[
            "REPLACE INTO",
            "PRAGMA",
            "ATTACH DATABASE",
            "DETACH DATABASE",
        ],
    };
    let common = [
        "SELECT",
        "INSERT INTO",
        "UPDATE",
        "DELETE FROM",
        "WITH",
        "CREATE",
        "ALTER",
        "DROP",
        "EXPLAIN",
        "BEGIN",
        "COMMIT",
        "ROLLBACK",
        "SAVEPOINT",
        "VALUES",
        "VACUUM",
        "ANALYZE",
        "REINDEX",
    ];
    common.into_iter().chain(own.iter().copied())
}

/// Whether it joins two expressions, or says something about one.
pub(super) fn is_operator(word: &str) -> bool {
    OPERATORS.contains(&word) || ["ILIKE", "SIMILAR TO", "GLOB", "MATCH"].contains(&word)
}

/// What may follow something complete, most likely first.
pub(super) fn after_operand(clause: Clause, engine: EngineKind) -> Vec<&'static str> {
    let own: &[&str] = match engine {
        EngineKind::Postgres => &["ILIKE", "SIMILAR TO"],
        EngineKind::Sqlite => &["GLOB", "MATCH"],
    };
    let groups: &[&[&str]] = match clause {
        Clause::Expression => &[OPERATORS, own, &["AS", "ORDER BY"]],
        Clause::Select => &[&["FROM", "AS"], &["OVER", "FILTER"], OPERATORS, own, UNIONS],
        Clause::From => &[
            JOINS,
            &["WHERE", "AS"],
            TAIL,
            UNIONS,
            &["RETURNING", "USING"],
        ],
        Clause::Join => &[&["ON", "USING", "AS"], JOINS, &["WHERE"], TAIL],
        Clause::On => &[
            OPERATORS,
            own,
            JOINS,
            &["WHERE"],
            TAIL,
            UNIONS,
            &["RETURNING"],
        ],
        Clause::Where => &[OPERATORS, own, TAIL, UNIONS, &["RETURNING"]],
        Clause::GroupBy => &[&["HAVING", "ORDER BY", "LIMIT"], UNIONS],
        Clause::Having => &[OPERATORS, own, &["ORDER BY", "LIMIT"], UNIONS],
        Clause::OrderBy => &[&[
            "ASC",
            "DESC",
            "NULLS FIRST",
            "NULLS LAST",
            "LIMIT",
            "OFFSET",
        ]],
        Clause::Limit => &[&["OFFSET"]],
        Clause::Update => &[&["SET", "AS"]],
        Clause::Set => &[&["WHERE", "FROM", "RETURNING"], OPERATORS],
        Clause::Insert => &[&["VALUES", "SELECT", "DEFAULT VALUES", "AS"]],
        Clause::Values => &[&["ON CONFLICT", "RETURNING"]],
        Clause::Conflict => &[&["DO NOTHING", "DO UPDATE SET", "WHERE", "RETURNING"]],
        Clause::Returning => &[&["AS"], OPERATORS],
        Clause::Alter => &[&[
            "ADD COLUMN",
            "DROP COLUMN",
            "ALTER COLUMN",
            "RENAME COLUMN",
            "RENAME TO",
            "ADD CONSTRAINT",
            "DROP CONSTRAINT",
        ]],
        Clause::Definition => &[&["ON", "AS", "CASCADE", "USING"]],
        Clause::With => &[],
    };
    groups
        .iter()
        .flat_map(|group| group.iter().copied())
        .collect()
}
