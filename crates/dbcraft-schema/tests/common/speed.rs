//! What the speed tests of both drivers have in common. Included with `#[path]`.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::services::{Refresh, SchemaCache};
use dbcraft_core::{DatabaseSession, QueryOptions};

/// Knows how many bytes are in use, to compare them with the estimate of the model.
struct Counting;

static IN_USE: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        IN_USE.fetch_add(layout.size(), Ordering::Relaxed);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        System.dealloc(pointer, layout)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Milliseconds of each pass: the median and the extremes.
pub fn summary(mut times: Vec<Duration>) -> String {
    times.sort();
    let ms = |i: usize| times[i].as_secs_f64() * 1e3;
    let last = times.len() - 1;
    let (middle, first, end) = (ms(last / 2), ms(0), ms(last));
    format!("{middle:.4} ms ({first:.4}-{end:.4}, {} passes)", last + 1)
}

/// `change` has to alter the schema each time, with `@` as the number of the pass.
pub async fn measure_cache(session: &mut dyn DatabaseSession, tables: usize, change: &str) {
    let mut times = Vec::new();
    for _ in 0..9 {
        let start = Instant::now();
        let model = session.read_schema().await.unwrap();
        times.push(start.elapsed());
        assert_eq!(model.tables.len(), tables);
    }
    println!("read, without cache: {}", summary(times));

    let before = IN_USE.load(Ordering::Relaxed);
    let model = session.read_schema().await.unwrap();
    let used = IN_USE.load(Ordering::Relaxed) - before;
    let (mb, estimate) = (used as f64 / 1e6, model.heap_size() as f64 / 1e6);
    println!("memory of the model: {mb:.1} MB in use, estimated as {estimate:.1} MB");
    drop(model);

    let cache = Arc::new(SchemaCache::default());
    cache.refresh(session).await.unwrap();
    let mut times = Vec::new();
    for _ in 0..1_001 {
        let start = Instant::now();
        let cached = cache.get();
        times.push(start.elapsed());
        assert!(cached.is_some());
    }
    println!("get: {}", summary(times));

    let mut times = Vec::new();
    for _ in 0..21 {
        let start = Instant::now();
        let refresh = cache.refresh(session).await.unwrap();
        times.push(start.elapsed());
        assert!(matches!(refresh, Refresh::Unchanged(_)));
    }
    println!("refresh, nothing changed: {}", summary(times));

    // Somebody keeps asking for the schema while it is read again.
    let done = Arc::new(AtomicBool::new(false));
    let reader = std::thread::spawn({
        let (cache, done) = (Arc::clone(&cache), Arc::clone(&done));
        move || {
            let mut times = Vec::new();
            while !done.load(Ordering::Relaxed) {
                let start = Instant::now();
                assert!(cache.get().is_some());
                times.push(start.elapsed());
                std::thread::sleep(Duration::from_millis(1));
            }
            times
        }
    });
    let mut times = Vec::new();
    for pass in 0..5 {
        let change = change.replace('@', &pass.to_string());
        let options = QueryOptions::default();
        session.execute(&change, options).await.unwrap();
        let start = Instant::now();
        let refresh = cache.refresh(session).await.unwrap();
        times.push(start.elapsed());
        assert!(matches!(refresh, Refresh::Updated(_)));
    }
    done.store(true, Ordering::Relaxed);
    println!("refresh, something changed: {}", summary(times));
    println!("get, meanwhile: {}", summary(reader.join().unwrap()));
}
