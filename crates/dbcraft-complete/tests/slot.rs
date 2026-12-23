mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use common::{postgres, table};
use dbcraft_complete::{complete, IndexSlot, Request};
use dbcraft_core::EngineKind;

#[test]
fn the_index_is_replaced_while_others_use_it() {
    let slot = IndexSlot::new(EngineKind::Postgres);
    let count = |slot: &IndexSlot| {
        let found = complete(&slot.get(), &Request::new("select * from t", 15));
        found.items.iter().filter(|p| p.label.len() == 2).count()
    };
    assert_eq!(count(&slot), 0);
    // Without a schema, the language is still there.
    assert!(!complete(&slot.get(), &Request::new("", 0)).items.is_empty());

    let models = [1, 2].map(|tables| {
        let mut model = postgres();
        let names = (0..tables).map(|i| format!("t{i}"));
        model.tables = names
            .map(|name| table("public", &name, &["a text"]))
            .collect();
        Arc::new(model)
    });
    slot.update(&models[0]);
    let is_over = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for i in 0..200 {
                slot.update(&models[i % 2]);
            }
            is_over.store(true, Ordering::Relaxed);
        });
        while !is_over.load(Ordering::Relaxed) {
            // Always one or the other, never something in between.
            assert!((1..=2).contains(&count(&slot)));
        }
    });

    let current = slot.get();
    slot.update(&models[1]);
    assert!(Arc::ptr_eq(&current, &slot.get()), "it was already there");
}
