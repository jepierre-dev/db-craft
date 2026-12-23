//! The cursor goes through every position of many texts, good and bad, and nothing fails.
mod common;

use common::{index, postgres, sqlite};
use dbcraft_complete::{complete, Request, SchemaIndex};

const TEXTS: &[&str] = &[
    "",
    ";;; ;",
    "select o.id, c.name as \"Full Name\" from orders o left join customers c on c.id = o.customer_id \
     where o.state in ('new', 'paid') and total > 10.5 group by 1, c.name having count(*) > 1 order by 2 desc limit 5;",
    "with recursive a (x) as (select 1 union all select x + 1 from a), b as materialized (select * from a) \
     select a.x, (select max(id) from orders o where o.id = a.x) from a, lateral (select * from b) q;",
    "insert into orders as t (id, state) values (1, 'new'), (2, 'paid') on conflict (id) do update \
     set state = excluded.state, total = default where t.id > 1 returning *;",
    "update public.orders o set state = 'paid', total = case o.state when 'new' then 1 else 2 end from \
     customers c where c.id = o.customer_id; delete from only orders using customers where true;",
    "create table x (id bigint primary key, a public.order_state default 'new', foreign key (id) references orders (id));\
     create unique index concurrently i on orders using btree (lower(\"Notes\")) where id > 0; alter table orders add column z int;",
    "explain (analyze, buffers) select extract(year from created_at)::int, x[1], a.b.c.* from customers;",
    "create function f() returns int as $fn$ begin; select 'a' from orders; end $fn$ language plpgsql; select f();",
    "selec * form orders wher ((( id = 'abc ;\n select | from customers where name = \"x",
    "select from where group by order having join on using ( , , ) . . .. ;",
    ")))) select * from ((((orders o join customers on (",
    "select 'año', \"ñandú 🦀\", /* 🦀 /* x */ */ 名前 from 表 as 別名 where 別名.列 = '🦀' -- fin 🦀\n and é.ü = $1;",
    "select `Id`, [Total] from [Orders] as `o x` where [o x].[Id] = 1; select [a from `b",
    "merge into orders o using customers c on o.id = c.id when matched then update set total = 1;",
    "a.\"b\".c.\"d\"\"e\".f.",
    "\"\"\"",
    "$$ $a$ $$ $1 $ E'\\'' X'00' 'it''s' -- ",
];

/// Checks what has to be true wherever the cursor is.
fn check(index: &SchemaIndex, sql: &str) -> usize {
    let mut found = 0;
    for cursor in 0..=sql.len() + 1 {
        let request = Request::new(sql, cursor);
        let result = complete(index, &request);
        let range = result.replace.clone();
        assert!(
            sql.get(range.clone()).is_some(),
            "{cursor} {range:?}\n{sql}"
        );
        if !result.items.is_empty() {
            assert!(
                range.start <= cursor && !sql[range.clone()].contains(';'),
                "{cursor}\n{sql}"
            );
        }
        assert!(result.items.len() <= request.limit);
        for item in &result.items {
            assert!(item.insert.is_char_boundary(item.caret) && !item.insert.is_empty());
        }
        if cursor % 7 == 0 {
            assert_eq!(result, complete(index, &request), "{cursor}\n{sql}");
        }
        found += result.items.len();
    }
    found
}

#[test]
fn no_position_fails() {
    for index in [index(postgres()), index(sqlite())] {
        let found: usize = TEXTS.iter().map(|sql| check(&index, sql)).sum();
        assert!(found > 10_000, "{found}");
        check(&index, &TEXTS.join("\n"));
    }
}

/// The same texts with pieces removed, repeated and swapped. The sequence is always the same.
#[test]
fn broken_texts_do_not_fail_either() {
    let indexes = [index(postgres()), index(sqlite())];
    let mut seed: u64 = 7;
    let mut random = |limit: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % limit.max(1)
    };
    let odd = [
        "(", ")", "'", "\"", ",", ".", ";", "[", "]", "`", "--", "/*", "$$", "\n", "🦀", "from",
        "with",
    ];
    for round in 0..150 {
        let mut chars: Vec<char> = TEXTS[random(TEXTS.len())].chars().collect();
        for _ in 0..1 + random(4) {
            let at = random(chars.len() + 1).min(chars.len());
            let end = (at + random(12)).min(chars.len());
            match random(3) {
                0 => drop(chars.drain(at..end)),
                1 => drop(chars.splice(at..at, odd[random(odd.len())].chars())),
                _ => {
                    let piece = chars[at..end].to_vec();
                    let to = random(chars.len() + 1);
                    drop(chars.splice(to..to, piece));
                }
            }
        }
        check(&indexes[round % 2], &chars.into_iter().collect::<String>());
    }
}

#[test]
fn absurd_nesting_is_only_slow_reading() {
    let index = index(postgres());
    for piece in [
        "(",
        "(select * from ",
        "with a as (",
        "case when ",
        "a.",
        "select (",
        "[",
        "\"",
        "`",
    ] {
        for index in [&index, &common::index(sqlite())] {
            let sql = piece.repeat(3_000);
            complete(index, &Request::new(&sql, sql.len()));
            complete(index, &Request::new(&sql, sql.len() / 2));
        }
    }
    // Views on top of views, each one twice the previous one.
    let mut sql = "with v0 as (select * from orders)".to_string();
    for i in 1..60 {
        let last = i - 1;
        sql.push_str(&format!(
            ", v{i} as (select a.*, b.* from v{last} a, v{last} b)"
        ));
    }
    sql.push_str(" select  from v59");
    let found = complete(&index, &Request::new(&sql, sql.len() - 9));
    assert!(!found.items.is_empty());
}
