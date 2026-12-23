//! Prints how long it takes to complete with 5,000 tables and 50,000 columns:
//! `cargo test --release -p dbcraft-complete --test speed -- --ignored --nocapture`
mod common;
#[path = "../../dbcraft-schema/tests/common/full_speed.rs"]
mod full_speed;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{foreign_key, table};
use dbcraft_complete::{complete_known, IndexSlot, Request, SchemaIndex, Statements};
use dbcraft_core::domain::schema::{OpaqueKind, OpaqueObject, QualifiedName, SchemaModel};
use dbcraft_core::EngineKind;

struct Counting;

static USED: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        USED.fetch_add(layout.size(), Ordering::Relaxed);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        USED.fetch_sub(layout.size(), Ordering::Relaxed);
        System.dealloc(pointer, layout)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const TABLES: usize = 5_000;
const ROUNDS: usize = 40;
const WORDS: [&str; 20] = [
    "order", "customer", "invoice", "stock", "payment", "ledger", "region", "vendor", "product",
    "ticket", "session", "audit", "budget", "route", "parcel", "contract", "sensor", "sample",
    "shift", "claim",
];

fn name(i: usize) -> String {
    format!("{}_{}_{i}", WORDS[i % 20], WORDS[i / 20 % 20])
}

/// Every table with ten columns and a foreign key, and a view for every ten tables.
fn model(engine: EngineKind) -> SchemaModel {
    let schema = |i: usize| match engine {
        EngineKind::Postgres => ["public", "sales", "archive"][i % 3],
        EngineKind::Sqlite => "main",
    };
    let mut model = SchemaModel::empty(engine);
    for i in 0..TABLES {
        let parent = i / 2;
        let columns: Vec<_> = [
            "id bigint".to_string(),
            format!("{}_id bigint", name(parent)),
        ]
        .into_iter()
        .chain((2..10).map(|c| format!("{}_{} text", WORDS[(i + c) % 20], WORDS[(i * c) % 20])))
        .collect();
        let columns: Vec<_> = columns.iter().map(String::as_str).collect();
        let mut new = table(schema(i), &name(i), &columns);
        let key = format!("{}_id", name(parent));
        let to = name(parent);
        let to = (schema(parent), to.as_str());
        new.constraints
            .push(foreign_key(&format!("fk_{i}"), &[&key], to, &["id"]));
        model.tables.push(new);
        if i % 10 == 0 {
            let table = QualifiedName::new(schema(i), name(i));
            model.opaque.push(OpaqueObject {
                id: dbcraft_core::domain::schema::ObjectId::generate(),
                kind: OpaqueKind::View,
                name: QualifiedName::new(schema(i), format!("v_{}", name(i))),
                parent: None,
                definition: Some(format!(
                    "CREATE VIEW {0}.v_{1} AS\n SELECT t.id,\n    count(*) AS total\n   FROM {0}.{1} t",
                    table.schema, table.name
                )),
            });
        }
    }
    model
}

/// A statement of 200 lines after `before` lines, in a file of 10,000.
fn file(model: &SchemaModel, before: usize) -> (String, usize, usize) {
    let write = |i: usize| {
        let name = &model.tables[i].name;
        format!("{}.{}", name.schema, name.name)
    };
    let mut lines = Vec::new();
    let fill = |lines: &mut Vec<String>, until: usize| {
        while lines.len() < until {
            let i = lines.len();
            lines.push(format!("-- Report {i}: it's the \"monthly\" one"));
            lines.push(format!("select a.id, 'text ; {i}' as label, count(*)"));
            lines.push(format!("  from {} a where a.id > {i}", write(i % TABLES)));
            lines.push(" group by a.id, 2 order by 1;".to_string());
        }
        lines.truncate(until);
    };
    fill(&mut lines, before);
    lines.push("with recent as (select id, 1 as one from v_order_order_0),".to_string());
    lines.push(format!("  grouped as (select * from {}, recent)", write(7)));
    lines.push("select r.one,".to_string());
    for i in 0..97 {
        lines.push(format!(
            "  case when t{}.id = {i} then 'a, b' else lower('x') end as c{i},",
            i % 40
        ));
    }
    lines.push("  g.*".to_string());
    lines.push(format!("from {} t0", write(4_000)));
    let mut table = 4_000;
    for i in 1..40 {
        let parent = table / 2;
        let next = if parent > 10 { parent } else { 4_000 + i };
        lines.push(format!("  join {} t{i}", write(next)));
        lines.push(format!("    on t{}.id = t{i}.id", i - 1));
        table = next;
    }
    lines.push("  join (select q.id from grouped q) g on g.id = t0.id".to_string());
    lines.push("where t0.id is not null".to_string());
    while lines.len() < before + 199 {
        lines.push(format!(
            "  and (t{}.id <> {} or t1.id in (1, 2, 3))",
            lines.len() % 40,
            lines.len()
        ));
    }
    lines.push("order by 1;".to_string());
    let start = lines[..before].iter().map(|l| l.len() + 1).sum();
    let end = lines.iter().map(|l| l.len() + 1).sum::<usize>() - 1;
    fill(&mut lines, 10_000);
    (lines.join("\n"), start, end)
}

struct Measured {
    p50: Duration,
    p95: Duration,
    max: Duration,
    worst: String,
}

/// Completes in many places of the statement, as if something had just been typed there. Without
/// `remembers`, as if the text had just been opened.
fn measure(
    index: &SchemaIndex,
    sql: &str,
    (start, end): (usize, usize),
    remembers: bool,
) -> Measured {
    let mut texts = Vec::new();
    let statement = &sql[start..end];
    let places = [
        ("select r.one,", " "),
        ("select r.one,", " c"),
        ("select r.one,", " order_id"),
        ("select r.one,", " t7."),
        ("select r.one,", " t7.i"),
        ("select r.one,", " g."),
        ("else lower('x') end as c50,", " co"),
        (" t0\n", "  join "),
        (" t0\n", "  join cus"),
        (" t0\n", "  join ord_inv"),
        (" t0\n", "  join oi"),
        (" t0\n", "  join zzzz"),
        (" t0\n", "  join sales."),
        ("where t0.id is not null", " and "),
        ("where t0.id is not null", " and t39."),
        ("where t0.id is not null", " and pay"),
        ("where t0.id is not null", " gr"),
        ("    on t38.id = t39.id", "\n  join customer_order_1 x on "),
        ("order by 1", ", "),
        ("order by 1", "; select cus"),
    ];
    for (after, typed) in places {
        let at = start + statement.find(after).expect(after) + after.len();
        texts.push((
            typed,
            format!("{}{typed}{}", &sql[..at], &sql[at..]),
            at + typed.len(),
        ));
    }
    let mut times = Vec::new();
    let mut known = Statements::default();
    for _ in 0..ROUNDS {
        for (typed, text, cursor) in &texts {
            if !remembers {
                known = Statements::default();
            }
            let clock = Instant::now();
            let found = complete_known(index, &Request::new(text, *cursor), &mut known);
            times.push((clock.elapsed(), *typed));
            assert!(
                !found.items.is_empty() || ["  join zzzz", "  join sales."].contains(typed),
                "{typed}"
            );
        }
    }
    times.sort();
    let at = |share: usize| times[(times.len() * share / 100).min(times.len() - 1)].0;
    let (max, worst) = times[times.len() - 1];
    Measured {
        p50: at(50),
        p95: at(95),
        max,
        worst: worst.trim().to_string(),
    }
}

#[test]
#[ignore = "only measures"]
fn five_thousand_tables_and_a_long_file() {
    full_speed::ask_for_full_speed();
    for engine in [EngineKind::Sqlite, EngineKind::Postgres] {
        let model = Arc::new(model(engine));
        let columns: usize = model.tables.iter().map(|t| t.columns.len()).sum();
        assert_eq!((model.tables.len(), columns), (TABLES, 50_000));
        let mut builds = Vec::new();
        for _ in 0..20 {
            let clock = Instant::now();
            drop(SchemaIndex::build(Arc::clone(&model)));
            builds.push(clock.elapsed());
        }
        builds.sort();
        let before = USED.load(Ordering::Relaxed);
        let index = SchemaIndex::build(Arc::clone(&model));
        let used = USED.load(Ordering::Relaxed) - before;
        println!(
            "{engine:?}: index built in {:.1?} (max {:.1?}), {} KB used, {} KB according to heap_size",
            builds[10], builds[19], used / 1024, index.heap_size() / 1024
        );

        for (name, before) in [("in the middle", 4_900), ("at the end", 9_800)] {
            let (sql, start, end) = file(&model, before);
            assert_eq!(sql.lines().count(), 10_000);
            assert_eq!(sql[start..end].lines().count(), 200);
            for (when, remembers) in [("just opened", false), ("typing", true)] {
                let found = measure(&index, &sql, (start, end), remembers);
                println!(
                    "  {name} of 10,000 lines, {when}: p50 {:.2?}, p95 {:.2?}, max {:.2?} (`{}`)",
                    found.p50, found.p95, found.max, found.worst
                );
                // The goal is a p95 of 3 ms. This is only to notice something much worse, on a
                // computer that may be busy.
                assert!(found.p50 < Duration::from_millis(15), "too slow");
            }
        }

        let slot = IndexSlot::new(engine);
        slot.update(&model);
        let mut gets: Vec<_> = (0..1_000)
            .map(|_| {
                let clock = Instant::now();
                std::hint::black_box(slot.get());
                clock.elapsed()
            })
            .collect();
        gets.sort();
        println!("  slot.get: p50 {:.0?}, max {:.0?}", gets[500], gets[999]);
    }
}
