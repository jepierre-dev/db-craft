use super::*;
use crate::services::sql_lexer::tokenize;

fn fmt(sql: &str) -> String {
    format_sql(sql, EngineKind::Postgres).unwrap_or_else(|| panic!("no se formateó: {sql}"))
}

/// Queries with everything that could go wrong when moving white space around.
const TRICKY: &[&str] = &[
    "select a,b , c from t where x=1 and y<>2 or z is distinct from 3 order by a desc nulls last,b limit 10 offset 5",
    "select 'it''s  --  x' ,\"Weird  \"\"Name\" , $tag$ body  ; -- $tag$ from t",
    "select a - -1, a -(-1), 1.5e3::numeric(10,2), x->>'k', x #>> '{a,b}', $1, :from, @set from t",
    "select 'a'\n  'b' as joined, e'x\\'  y', u&'d\\0061t', x'AB' from t",
    "select a, -- primera\n b /* bloque\n  suelto */, c\n-- antes del from\nfrom t -- fin",
    "with recursive r as (select 1 n union all select n+1 from r where n<5), s as (select * from r) select * from s join r using(n) left outer join t on t.id=s.n and t.x between 1 and 2 and t.y=3",
    "insert into t (a,b) values (1,'x'),(2,'y') on conflict (a) do update set b=excluded.b, a=1 returning *",
    "update t set a=(select max(b) from c where c.id=t.id), b=case when a=1 and b=2 then 'x' else 'y' end where id in (1,2,3)",
    "delete from t using u where t.id=u.id;select extract(year from d), count(*) filter (where a and b), sum(x) over (partition by y order by z) from t group by 1,2 having count(*)>1",
    "select distinct on (a, b) a, b, c from t; select distinct a, b from t",
    "select [order  from], `group  by`, arr[1:2], array[1, 2] from t",
    "create table t (id int primary key,  name text not null default 'x')  ;  drop table if exists t",
    "create function f() returns int as $$ begin  return 1; end $$ language plpgsql;",
    "select t.order, t.\"group\", x.from from public.select as from",
    "-- solo un comentario",
    "",
    " \n ",
    ";;",
    "(select 1) union (select 2)",
    "select ((1)), (select a, b from t), f((select 1), 2)",
    "select 1\n\n\n;\n\n\nselect 2 -- x\n;",
    "select 'ñandú', año from niños where é='á'",
    "select '1' /* c */ '2', a/**/b, 1 -/* x */- 1",
    "select 1 -- uno\r\nfrom t\r\nwhere a = 1\r\n",
    "select case when a then b",
    "select 'sin cerrar",
    "select /* sin cerrar",
    ") ) select (",
];

/// Texts of the code tokens, in uppercase only when they are plain words.
fn code(sql: &str) -> Vec<String> {
    tokenize(sql)
        .iter()
        .map(|t| match t.kind {
            crate::services::sql_lexer::TokenKind::Word => t.text(sql).to_uppercase(),
            _ => t.text(sql).to_string(),
        })
        .collect()
}

#[test]
fn code_tokens_are_the_same_before_and_after() {
    for sql in TRICKY {
        assert_eq!(code(sql), code(&fmt(sql)), "{sql}");
    }
}

#[test]
fn comments_end_where_the_engine_says() {
    use EngineKind::{Postgres, Sqlite};
    for (sql, engine) in [
        ("select 1 -- a\r,2 from t", Postgres),
        ("select 1 -- a\r,2\nfrom t", Sqlite),
        ("select 1 /* /* */ , 2 -- */\nfrom t", Sqlite),
        ("select 1 /* /* */ , 2 */ from t", Postgres),
        ("select [it's], `a'b`, 'c   d' from t", Sqlite),
        ("select e'a'\n  '\\'', 2 from t", Postgres),
    ] {
        let once = format_sql(sql, engine).unwrap_or_else(|| panic!("{engine}: {sql:?}"));
        assert_eq!(format_sql(&once, engine).as_ref(), Some(&once), "{sql:?}");
    }
}

#[test]
fn formatting_twice_changes_nothing() {
    for sql in TRICKY {
        let once = fmt(sql);
        assert_eq!(fmt(&once), once, "{sql}");
    }
}

#[test]
fn comments_survive_in_order() {
    let comments = |sql: &str| -> Vec<String> {
        scan(sql, EngineKind::Postgres)
            .unwrap()
            .iter()
            .filter(|p| p.is_comment())
            .map(|p| p.text.to_string())
            .collect()
    };
    for sql in TRICKY {
        assert_eq!(comments(sql), comments(&fmt(sql)), "{sql}");
    }
}

#[test]
fn a_query_gets_one_clause_per_line() {
    assert_eq!(
        fmt("select a, count(*) from t left join u on u.id=t.id and u.x=1 where a=1 and b between 1 and 2 group by a order by 2 desc;"),
        "SELECT\n    a,\n    count(*)\nFROM t\nLEFT JOIN u ON u.id=t.id\n    AND u.x=1\n\
         WHERE a=1\n    AND b BETWEEN 1 AND 2\nGROUP BY a\nORDER BY 2 DESC;"
    );
}

#[test]
fn subqueries_are_indented() {
    assert_eq!(
        fmt("with x as (select 1), y as (select 2) select * from x where a in (select b from y)"),
        "WITH x AS (\n    SELECT 1\n),\ny AS (\n    SELECT 2\n)\nSELECT * FROM x\n\
         WHERE a IN (\n    SELECT b\n    FROM y\n)"
            .replace("SELECT * FROM x", "SELECT *\nFROM x")
    );
}

#[test]
fn names_keep_their_case() {
    assert_eq!(
        fmt("select key, first, desc from T where t.Order = :From"),
        "SELECT\n    key,\n    first,\n    desc\nFROM T\nWHERE t.Order = :From"
    );
    assert_eq!(fmt("select 1 as left"), "SELECT 1 AS left");
}

#[test]
fn ddl_only_changes_the_case_of_keywords() {
    assert_eq!(
        fmt("create table t (\n  id   int primary key,\n  b text\n);"),
        "CREATE TABLE t (\n  id   int PRIMARY KEY,\n  b text\n);"
    );
}

#[test]
fn gives_up_when_a_name_contains_a_quote() {
    assert_eq!(
        format_sql("select [it's], 'a   b' from t", EngineKind::Postgres),
        None
    );
    assert_eq!(
        format_sql("select `it's`, 'a   b' from t", EngineKind::Postgres),
        None
    );
    assert_eq!(
        format_sql("select arr[1 from t", EngineKind::Postgres),
        None
    );
}

#[test]
fn only_the_touched_statements_are_formatted() {
    let sql = "select 1  ;  select 'a;  b'  as x  ; select   3";
    let inside_the_string = sql.find(";  b").unwrap();
    let (range, text) = format_statements_in(
        sql,
        inside_the_string..inside_the_string + 1,
        EngineKind::Postgres,
    )
    .unwrap();
    assert_eq!(&sql[range], "select 'a;  b'  as x");
    assert_eq!(text, "SELECT 'a;  b' AS x");
}

#[test]
fn random_token_soup_keeps_its_code_or_is_left_alone() {
    const PARTS: &[&str] = &[
        "select",
        "from",
        "where",
        "and",
        "between",
        "(",
        ")",
        ",",
        ";",
        "'a'",
        "'b'",
        "\"q\"",
        "[",
        "]",
        "`",
        "-",
        "--c\n",
        "/*k*/",
        "\n",
        " ",
        "  ",
        "x",
        "1",
        ".",
        ":",
        "case",
        "end",
        "set",
        "values",
        "on",
        "join",
        "left",
        "distinct",
        "order by",
        "$$ a  b $$",
        "e'\\''",
        "=",
        "as",
        "with",
        "union",
        "\r\n",
        "insert",
        "update",
        "/",
        "*",
        "not",
        "é",
    ];
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    for _ in 0..20_000 {
        let mut sql = String::new();
        for _ in 0..14 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            sql.push_str(PARTS[(seed % PARTS.len() as u64) as usize]);
        }
        if let Some(formatted) = format_sql(&sql, EngineKind::Postgres) {
            assert_eq!(code(&sql), code(&formatted), "{sql:?}");
            assert_eq!(
                format_sql(&formatted, EngineKind::Postgres),
                Some(formatted.clone()),
                "{sql:?}"
            );
        }
    }
}
