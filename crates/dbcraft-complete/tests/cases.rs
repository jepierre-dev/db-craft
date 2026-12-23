//! Where the cursor is, as `|`, and what is proposed first. After `!`, what must not be there.
mod common;

use common::{at, index, postgres, sqlite};
use dbcraft_complete::SchemaIndex;

fn check(index: &SchemaIndex, cases: &str) {
    let mut failures = Vec::new();
    let lines: Vec<_> = cases
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    for case in lines.chunks(2) {
        let [sql, expected] = case else {
            panic!("no expectation for {case:?}");
        };
        let expected = expected
            .strip_prefix("=> ")
            .unwrap_or_else(|| panic!("{expected}"));
        let (first, absent) = expected.split_once(" ! ").unwrap_or((expected, ""));
        let first: Vec<_> = first.split(" ; ").collect();
        let (_, found) = at(index, sql, &[]);
        let all: Vec<_> = found.items.iter().map(|p| p.insert.as_str()).collect();
        let is_right = match first[..] {
            ["nothing"] => all.is_empty(),
            _ => all.starts_with(&first),
        };
        let is_absent = |name: &str| name.is_empty() || !all.contains(&name);
        if !is_right || !absent.split(" ; ").all(is_absent) {
            let start: Vec<_> = all.iter().take(first.len() + 3).collect();
            failures.push(format!("{sql}\n   expected {expected}\n   found {start:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn tables() {
    check(
        &index(postgres()),
        r#"
        select * from |
        => big_orders ; customers ; events ; order_items ; orders ; "user" ; depot.customers ; depot.stock ; depot.restock() ! order_total()
        select * from oi|
        => order_items
        select * from ord|
        => order_items ; orders ; big_orders
        select * from orders|
        => orders
        select * from public.|
        => big_orders ; customers ; events ; order_items ; orders ; "user" ! stock ; depot.stock
        select * from depot.|
        => customers ; stock ; restock()
        select * from "us|
        => "user"
        select * from orders o join |
        => customers ; events ; order_items ; big_orders
        update | set
        => customers ; events ; order_items ; orders ; "user" ! depot.restock()
        insert into |
        => customers
        delete from |
        => customers
        select * from (|
        => big_orders
        with big as (select 1), small as (select 2) select * from |
        => small ; big ; big_orders
        with big as (select 1) insert into b|
        => big_orders ! big
        select a is distinct from | from orders
        => id
        select extract(year from |) from customers
        => id ; name
        drop table if exists |
        => customers
        create index i on |
        => customers
    "#,
    );
}

#[test]
fn columns() {
    check(
        &index(postgres()),
        r#"
        select | from orders o
        => id ; customer_id ; state ; total ; tax ; "Notes" ; o. ; distinct
        select o.t| from orders o
        => total ; tax
        select | from orders o join customers c on true
        => o.id ; customer_id ; state ; total ; tax ; "Notes" ; c.id ; name ; email
        select u.| from public.user u
        => id ; "order" ; "Full Name"
        select | from orders o, orders o2 where
        => o.id ; o.customer_id
        select orders.| from orders
        => id ; customer_id
        select orders.|
        => id ; customer_id
        select Full| 
        => "Full Name"
        select sku|
        => sku
        select b.| from big_orders b
        => id ; customer ; amount ; state ; count
        select e.| from events e
        => order_id ; kind ; price
        select q.| from (select id, name as who, lower(email), 1 from customers) q
        => id ; who ; lower
        select q.| from (select c.*, 1 as one from customers c) q
        => id ; name ; email ; created_at ; one
        select q.| from (values (1, 2)) q (a, b)
        => a ; b
        with x (a, b) as (select id, total from orders) select | from x
        => a ; b ; x.
        with recursive t as (select 1 as n union all select | from t) select 1
        => n ; t.
        with a as (select 1 as x), b as (select | from a) select 1
        => x ; a. ! b.
        with d as (delete from orders returning id, total) select | from d
        => id ; total ; d.
        select * from customers c where exists (select 1 from orders o where |)
        => id ; customer_id ; state ; total ; tax ; "Notes" ; c.id ; name
        select * from customers c where exists (select 1 from orders where cust|)
        => customer_id
        select * from customers c, (select | from orders) q
        => id ; customer_id ! name ; c.
        select * from customers c, lateral (select | from orders) q
        => id ; customer_id ; state ; total ; tax ; "Notes" ; c.id ; name
        select * from (orders o join customers c on o.id = c.|)
        => id ; name ; email
        select count(| from orders
        => id ; customer_id
        select id from orders union select | from customers
        => id ; name ; email
        select id as total_id from orders order by to|
        => total_id ; total
        select id from orders; select | from customers
        => id ; name
        update orders set |
        => id ; customer_id ; state ; total ; "Notes" ! tax
        update orders set total = 1, | where id = 1
        => id ; customer_id ; state ; "Notes" ! total
        update orders o set total = 1 from customers c where |
        => o.id ; customer_id
        insert into orders (id, |) values (1)
        => customer_id ; state ; total ; "Notes" ! id ; tax
        insert into orders (id) select | from customers
        => id ; name ; email ; created_at ! customer_id
        insert into orders (id) values (1) on conflict (|)
        => id ; customer_id
        insert into orders (id) values (1) on conflict (id) do update set total = excluded.t|
        => total ; tax
        insert into orders (id) values (1) returning |
        => id ; customer_id
        select * from customers a join customers b using (|)
        => id ; name ; email ; created_at
        create index i on orders (|)
        => id ; customer_id
        alter table orders drop column |
        => id ; customer_id
    "#,
    );
}

#[test]
fn join_conditions() {
    check(
        &index(postgres()),
        r#"
        select * from orders o join customers c on |
        => o.customer_id = c.id ; o.id
        select * from customers join orders on |
        => orders.customer_id = customers.id
        select * from order_items i join depot.stock s on |
        => i.warehouse_id = s.warehouse_id AND i.sku = s.sku
        select * from events e join orders on |
        => e.order_id = orders.id
        select * from customers c join orders o on o.customer_id = c.id join order_items i on ord|
        => i.order_id = o.id ; order_id
        select * from customers c join depot.stock s on |
        => id ! c.id = s.sku
        select * from orders o join customers c on o.|
        => id ; customer_id
        select * from orders o join customers c on o.id = |
        => o.id ! o.customer_id = c.id
    "#,
    );
}

#[test]
fn enum_values() {
    check(
        &index(postgres()),
        r#"
        select * from orders where state = |
        => 'new' ; 'paid' ; 'it''s sent' ; id
        select * from orders o where o.state <> p|
        => 'paid'
        select * from orders o where o.state != i|
        => 'it''s sent'
        select * from orders where state not in ('new', |)
        => 'new' ; 'paid' ; 'it''s sent'
        select case state when | end from orders
        => 'new' ; 'paid'
        select case state when 'new' then 1 when | end from orders
        => 'new' ; 'paid'
        update orders set state = |
        => 'new' ; 'paid'
        insert into orders (id, state) values (1, |)
        => 'new' ; 'paid' ; 'it''s sent' ; default ! id
        insert into orders values (1, 2, |)
        => 'new' ; 'paid'
        select * from big_orders b where b.state = |
        => 'new' ; 'paid'
        select * from orders where total = |
        => id
        select * from orders where state = '|'
        => new ; paid ; it''s sent
        select * from orders where state = 'pa|id' and id = 1
        => paid ! new
        select * from orders where state = 'n| and "Notes" = 'x'
        => new' ! paid'
        select * from orders where state in ('new', 'it''s|
        => it''s sent'
        insert into orders (id, state) values (1, '|')
        => new ; paid ; it''s sent
    "#,
    );
}

#[test]
fn keywords_functions_and_types() {
    check(
        &index(postgres()),
        r#"
        |
        => SELECT ; INSERT INTO ; UPDATE ; DELETE FROM ; WITH
        se|
        => select ; set
        SELECT id |
        => FROM ; AS ! OVER ; THEN
        SELECT count(*) |
        => FROM ; AS ; OVER ; FILTER
        select * |
        => from ! as
        select id | from orders
        => as ! from
        SELECT id fr|
        => FROM
        select * from orders |
        => join ; left join ! using ; returning ; set
        delete from orders |
        => where ; as ; returning ; using ! limit ; join ; group by
        select * from orders join customers |
        => on ; using ; as ! where
        select * from orders cross join customers |
        => as ; join ! on ; using
        select * from orders join customers using (id) |
        => join ! on ; using ; as
        select * from orders o join customers c |
        => on ; using
        select * from orders o left |
        => join ; outer join
        select * from orders where id = 1 gb|
        => group by
        select * from orders where id is |
        => null ; not null
        select id from orders order by id |
        => asc ; desc
        select case when id = 1 |
        => then ; and ! from
        select case when id = 1 then 2 |
        => when ; else ; end
        select count(*) over (partition by id |) from orders
        => order by ! having
        with x |
        => as
        with x as (select 1) |
        => select ; insert into
        select * from orders union |
        => select ; values ; all
        insert into orders (id) |
        => values ; select
        select coal|
        => coalesce()
        select coal|(1)
        => coalesce
        select order_t|
        => order_total()
        select res|
        => depot.restock()
        call |
        => close_day() ! order_total()
        select id::|
        => integer ; bigint
        select cast(id as ord|)
        => order_state
        alter table orders |
        => add column ; drop column
        alter table orders add column x |
        => integer
    "#,
    );
}

#[test]
fn nothing_where_nothing_fits() {
    check(
        &index(postgres()),
        r#"
        select 1 -- |
        => nothing
        select /* | */ 1
        => nothing
        select 'ab|c'
        => nothing
        select * from orders where "Notes" = 'n|
        => nothing
        select * from orders where state = E'n|'
        => nothing
        select * from orders where (total > 1 |)
        => and ! as ; order by
        select $$ | $$
        => nothing
        select id as |
        => nothing
        with |x as (select 1) select 1
        => recursive
        with x (|)
        => nothing
        select 1|
        => nothing
        select 1.|
        => nothing
        select id from orders limit |
        => nothing
        select nope.| from orders
        => nothing
        create table |
        => nothing
        whatever |
        => nothing
    "#,
    );
}

#[test]
fn sqlite_has_its_own_rules() {
    check(
        &index(sqlite()),
        r#"
        select * from |
        => customers ; Orders ; search ; summary ; years ; old.customers
        select * from ORDERS|
        => Orders
        select * from OLD.|
        => customers ; years
        select * from orders o join customers c on |
        => o.CustomerId = c.Id ; o.Id ; CustomerId ; Total ; c.Id ; Name
        select O.| from orders o
        => Id ; CustomerId ; Total
        select s.| from summary s
        => who ; spent
        select | from search
        => title ; body ; search. ! tokenize
        select * from [cust|
        => "customers" ; "old"."customers"
        select * from old.customers c where c.|
        => Id ; Reason
        select * from orders where Total g|
        => glob
        select j.| from json_each('[]') j
        => key ; value
        select group|
        => group_concat() ! ilike
        select id| from customers
        => Id
    "#,
    );
}

#[test]
fn the_search_path_decides_who_needs_a_schema() {
    let index = index(postgres());
    let first = |path: &[&str], sql| {
        let path: Vec<_> = path.iter().map(|s| s.to_string()).collect();
        let items = at(&index, sql, &path).1.items;
        items.into_iter().map(|p| p.insert).collect::<Vec<_>>()
    };
    let customers = "select * from customers|";
    assert_eq!(
        first(&["depot", "public"], customers),
        ["customers", "public.customers"]
    );
    assert_eq!(
        first(&["public", "depot"], customers),
        ["customers", "depot.customers"]
    );
    assert_eq!(
        first(&["public", "depot"], "select * from stock|"),
        ["stock", "restock()"]
    );
    assert_eq!(
        first(&["depot"], "select c.| from customers c"),
        ["id", "code"]
    );
    assert_eq!(
        first(&["other"], "select * from orders|"),
        ["public.orders", "public.big_orders", "public.order_items"]
    );
}

#[test]
fn what_is_replaced_and_how_it_looks() {
    let index = index(postgres());
    for (sql, range, new_name) in [
        ("select * from ord|ers x", 14..20, false),
        ("select * from public.or|", 21..23, false),
        ("select * from | x", 14..14, false),
        ("select \"No|tes\" from orders", 7..14, false),
        ("select \"No| from orders", 7..10, false),
        ("select * from orders o|", 21..22, true),
        ("select * from orders o j|", 23..24, false),
        ("select id |", 10..10, true),
    ] {
        let (_, found) = at(&index, sql, &[]);
        assert_eq!(
            (found.replace, found.may_be_new_name),
            (range, new_name),
            "{sql}"
        );
    }
    let (_, found) = at(
        &index,
        "select ord| from orders o join customers c on true",
        &[],
    );
    let shown: Vec<_> = found
        .items
        .iter()
        .map(|p| (p.label.as_str(), p.detail.as_str(), p.caret))
        .collect();
    assert_eq!(shown[0], ("order_total", "(target bigint) → numeric", 12));
    let (_, found) = at(
        &index,
        "select | from orders o join customers c on true",
        &[],
    );
    assert_eq!(found.items[3].detail, "numeric(12,2) · o");
    // One that would be ambiguous shows whose it is, as it is inserted.
    let shown = |label: &str| found.items.iter().filter(|p| p.label == label).count();
    assert_eq!((shown("o.id"), shown("c.id"), shown("id")), (1, 1, 0));
}

#[test]
fn the_limit_keeps_the_best() {
    let index = index(postgres());
    let sql = "select  from orders";
    let request = dbcraft_complete::Request {
        limit: 3,
        ..dbcraft_complete::Request::new(sql, 7)
    };
    let few = dbcraft_complete::complete(&index, &request);
    assert!(few.truncated);
    let all = at(&index, "select | from orders", &[]).1;
    assert!(!all.truncated);
    assert_eq!(few.items[..], all.items[..3]);
}
