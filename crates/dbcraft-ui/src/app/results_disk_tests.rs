//! What the user sees when the temporary file of a result fails.
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use dbcraft_core::SpillFile;

use super::*;
use crate::state::Level;

/// A disk with little room that can also stop answering.
#[derive(Clone, Default)]
struct Disk {
    room: Arc<AtomicUsize>,
    broken: Arc<AtomicBool>,
    /// Reads wait while it is set.
    held: Arc<AtomicBool>,
    data: Arc<Mutex<Vec<u8>>>,
}

impl SpillStorage for Disk {
    fn create(&self) -> io::Result<Box<dyn SpillFile>> {
        Ok(Box::new(self.clone()))
    }
}

impl SpillFile for Disk {
    fn append(&self, bytes: &[u8]) -> io::Result<u64> {
        let mut data = self.data.lock().unwrap();
        if data.len() + bytes.len() > self.room.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let offset = data.len() as u64;
        data.extend_from_slice(bytes);
        Ok(offset)
    }

    fn read(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        while self.held.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        if self.broken.load(Ordering::Relaxed) {
            return Err(io::Error::other("dispositivo desconectado"));
        }
        let start = offset as usize;
        buffer.copy_from_slice(&self.data.lock().unwrap()[start..start + buffer.len()]);
        Ok(())
    }
}

const ROWS: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE \
     i < 200000) SELECT i, 'texto ' || i AS t FROM n";

fn program(room: usize) -> (Program, Disk) {
    let disk = Disk::default();
    disk.room.store(room, Ordering::Relaxed);
    let mut program = Program::with_storage(100_000, Box::new(disk.clone()));
    program.connect(ConnectionConfig::sqlite_memory("x"));
    (program, disk)
}

fn errors(app: &DbCraftApp) -> Vec<String> {
    let entries = app.messages.entries().iter();
    let errors = entries.filter(|m| m.level == Level::Error);
    errors.map(|m| m.text.clone()).collect()
}

#[test]
fn a_full_disk_keeps_the_rows_already_read_and_says_what_to_do() {
    let (mut program, disk) = program(1_000_000);
    program.run(ROWS);
    program.app.read_more(true);
    program.wait("llenar el disco", |app| {
        app.active_tab().unwrap().view.paging.stopped.is_some()
    });
    let kept = program.rows().rows.len();
    assert!((1_000..200_000).contains(&kept), "{kept}");
    assert_eq!(
        program.rows().rows.iter().filter(|r| r.is_ok()).count(),
        kept
    );

    let shown = errors(&program.app);
    assert_eq!(shown.len(), 1, "{shown:?}");
    let reason = program.tab().view.paging.stopped.clone().unwrap();
    for text in [&shown[0], &reason] {
        assert!(text.contains("disco está lleno"), "{text}");
        assert!(text.contains("Libera espacio"), "{text}");
        assert!(!text.contains("interno"), "{text}");
    }
    assert!(reason.contains(&format!("{kept} filas")), "{reason}");

    // The session is still good, and with room again the query can be read whole.
    program.run("SELECT 1");
    disk.room.store(usize::MAX, Ordering::Relaxed);
    program.run(ROWS);
    program.app.read_more(true);
    program.wait("leer todo", |app| rows(app).is_some_and(|rs| !rs.truncated));
    assert_eq!(program.rows().rows.len(), 200_000);
}

#[test]
fn a_disk_full_from_the_start_is_explained_too() {
    let (mut program, _) = program(0);
    program.app.max_rows = 50_000;
    let id = program.tab().id;
    program
        .app
        .start_statements(id, vec![ROWS.to_string()], None);
    program.settle();
    let error = program.tab().last_error.clone().expect("an error");
    assert!(error.contains("disco está lleno"), "{error}");
    program.run("SELECT 1");
}

#[test]
fn rows_that_cannot_be_read_back_are_reported_once() {
    let (mut program, disk) = program(usize::MAX);
    program.run(ROWS);
    program.app.read_more(true);
    program.wait("leer todo", |app| rows(app).is_some_and(|rs| !rs.truncated));

    disk.broken.store(true, Ordering::Relaxed);
    let total = program.rows().rows.len();
    let grid = &mut program.tab_mut().view.grid;
    grid.scroll_to(0.0, f64::MAX, total);
    program.wait("avisar", |app| !errors(app).is_empty());
    // Neither waiting nor visiting other rows repeats it.
    for step in 0..100 {
        let grid = &mut program.tab_mut().view.grid;
        grid.scroll_to(0.0, f64::from(4_000_000 - step * 20_000), total);
        program.frame();
        std::thread::sleep(Duration::from_millis(3));
    }
    let shown = errors(&program.app);
    assert_eq!(shown.len(), 1, "{} messages: {:?}", shown.len(), shown[0]);
    assert!(shown[0].contains("dispositivo desconectado"));
}

/// Cost of a result that does not fit in the 256 MB of the program. Run it in release:
/// `cargo test --release -p dbcraft-ui spill_cost_on_disk -- --ignored --nocapture`
///
/// Compare it with `spill_cost_in_memory`, each in its own run, so that neither starts with what
/// the other left in memory.
#[test]
#[ignore = "measurement"]
fn spill_cost_on_disk() {
    measure("256 MB", 256 * MB);
}

#[test]
#[ignore = "measurement"]
fn spill_cost_in_memory() {
    measure("in memory", usize::MAX);
}

const MB: usize = 1024 * 1024;

fn measure(name: &str, limit: usize) {
    crate::full_speed::ask_for_full_speed();
    let total: usize = 6_000_000;
    let sql = format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {total}) \
         SELECT i AS id, i * 7919 % 100003 AS customer_id, i % 50 AS quantity, \
         (i % 99991) * 0.25 AS price, 'Cliente ' || (i * 31 % 250000) AS name, \
         'user' || i || '@example.com' AS email, \
         CASE i % 4 WHEN 0 THEN 'pending' WHEN 1 THEN 'paid' WHEN 2 THEN 'shipped' \
         ELSE 'cancelled' END AS status, \
         date('2020-01-01', '+' || (i % 2000) || ' days') AS created_at, \
         CASE WHEN i % 5 = 0 THEN 'nota ' || i END AS note, i % 2 AS active FROM n"
    );
    let folder = Folder::new();
    let spill = folder.0.join("spill");
    let mut program = Program::new(limit, &spill);
    program.connect(ConnectionConfig::sqlite_memory("x"));
    let start = Instant::now();
    program.run(&sql);
    program.app.read_more(true);
    while program.rows().truncated {
        assert!(errors(&program.app).is_empty());
        program.frame();
        std::thread::sleep(Duration::from_millis(1));
    }
    let read = start.elapsed().as_secs_f64();
    println!(
        "{name}: {total} rows in {read:.1} s, {} MB in memory",
        program.pool.memory_used() / MB
    );

    // Jumps to rows at the end, which are the ones on disk.
    let mut jumps = Vec::new();
    for jump in 0..40 {
        let row = total - 1 - jump * 33_331;
        let start = Instant::now();
        let grid = &mut program.tab_mut().view.grid;
        grid.scroll_to(
            0.0,
            row as f64 * f64::from(crate::state::grid::ROW_HEIGHT),
            total,
        );
        program.frame();
        while program.rows().rows.view(row).is_none() {
            std::thread::yield_now();
            program.frame();
        }
        jumps.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    jumps.sort_by(f64::total_cmp);
    println!(
        "{name}: jump, median {:.2} ms, worst {:.2} ms",
        jumps[20], jumps[39]
    );

    // Five seconds of fast scrolling, 60 frames per second and 100 rows per frame.
    let (mut frames, mut incomplete) = (Vec::new(), 0);
    for step in 0..300 {
        let row = total - 1_000_000 + step * 100;
        let grid = &mut program.tab_mut().view.grid;
        grid.scroll_to(
            0.0,
            row as f64 * f64::from(crate::state::grid::ROW_HEIGHT),
            total,
        );
        incomplete += usize::from(program.rows().rows.view(row).is_none());
        let start = Instant::now();
        program.frame();
        frames.push(start.elapsed().as_secs_f64() * 1000.0);
        std::thread::sleep(Duration::from_millis(16));
    }
    frames.sort_by(f64::total_cmp);
    println!(
        "{name}: scroll, median {:.2} ms, p95 {:.2} ms per frame of the whole window, \
             {incomplete} of 300 frames waited for the disk",
        frames[150], frames[285]
    );

    let start = Instant::now();
    assert_eq!(
        program.rows().rows.iter().filter(|r| r.is_ok()).count(),
        total
    );
    println!(
        "{name}: going through every row, {:.1} s",
        start.elapsed().as_secs_f64()
    );
}

#[path = "results_missing_tests.rs"]
mod missing;
