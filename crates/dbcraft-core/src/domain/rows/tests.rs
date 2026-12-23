use std::sync::Mutex;

use super::*;
use crate::domain::rows::RowPool;
use crate::ports::spill::{SpillFile, SpillStorage};

#[derive(Default)]
struct MemoryFile(Mutex<Vec<u8>>);

impl SpillFile for MemoryFile {
    fn append(&self, data: &[u8]) -> io::Result<u64> {
        let mut file = self.0.lock().unwrap();
        let at = file.len() as u64;
        file.extend_from_slice(data);
        Ok(at)
    }
    fn read(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        let at = offset as usize;
        buffer.copy_from_slice(&self.0.lock().unwrap()[at..at + buffer.len()]);
        Ok(())
    }
}

struct MemoryStorage;

impl SpillStorage for MemoryStorage {
    fn create(&self) -> io::Result<Box<dyn SpillFile>> {
        Ok(Box::<MemoryFile>::default())
    }
}

fn text(s: impl Into<String>) -> DbValue {
    DbValue::Text(s.into())
}

fn sample(row: i64) -> Vec<DbValue> {
    vec![
        DbValue::Int(row * 1_000_003 - 5),
        DbValue::Float(row as f64 / 3.0),
        DbValue::Decimal(format!("{row}.10")),
        text(["a", "", "ñandú"][row as usize % 3]),
        text(format!("fila {row}")),
        if row % 7 == 0 {
            DbValue::Null
        } else {
            DbValue::Bytes(vec![row as u8; 3])
        },
        DbValue::Bool(row % 2 == 0),
        DbValue::Null,
        match row % 4 {
            0 => DbValue::Int(row),
            1 => text("mixto"),
            2 => DbValue::Null,
            _ => DbValue::Array(vec![text("x"), DbValue::Array(vec![DbValue::Int(row)])]),
        },
    ]
}

fn build(rows: i64, space: Arc<RowSpace>) -> Result<RowStore, DbError> {
    let mut builder = RowStoreBuilder::new(9, space);
    for row in 0..rows {
        sample(row).iter().for_each(|v| builder.push(v.into()));
        builder.end_row()?;
    }
    builder.finish()
}

#[test]
fn every_type_comes_back_exactly_as_it_was() {
    let store = build(10_000, RowSpace::unlimited()).unwrap();
    assert_eq!(store.len(), 10_000);
    for (row, view) in store.iter().enumerate() {
        assert_eq!(view.unwrap().to_values(), sample(row as i64));
    }
    assert!(store.access(10_000).is_none());
}

#[test]
fn extreme_numbers_survive_packing() {
    let values = vec![
        vec![DbValue::Int(i64::MIN), DbValue::Float(f64::MIN_POSITIVE)],
        vec![DbValue::Int(i64::MAX), DbValue::Float(-0.0)],
        vec![DbValue::Null, DbValue::Float(f64::INFINITY)],
        vec![DbValue::Int(0), DbValue::Null],
    ];
    let store = RowStore::from(values.clone());
    let back: Vec<_> = (0..4).map(|r| store.row(r).unwrap()).collect();
    assert_eq!(back, values);
}

#[test]
fn pages_are_appended_in_order() {
    let mut store = RowStore::from(vec![vec![DbValue::Int(1)], vec![DbValue::Int(2)]]);
    store.append(RowStore::from(vec![vec![text("tres")]]));
    store.append(RowStore::default());
    assert_eq!(store.len(), 3);
    assert_eq!(store.value(1, 0), Some(DbValue::Int(2)));
    assert_eq!(store.value(2, 0), Some(text("tres")));
}

#[test]
fn past_the_budget_rows_go_to_disk_and_come_back_on_request() {
    let pool = RowPool::new(400_000, Some(Box::new(MemoryStorage)));
    let store = build(20_000, RowSpace::new(Arc::clone(&pool))).unwrap();
    assert!(pool.memory_used() <= 400_000);
    assert!(store.view(0).is_some());

    let on_disk = |row: &usize| store.view(*row).is_none();
    let row = (0..20_000).find(on_disk).expect("some rows on disk");
    let Some(RowAccess::Pending(rows)) = store.access(row) else {
        panic!("the row should still be on disk");
    };
    assert!(rows.claim());
    assert!(!rows.claim(), "a block must be requested only once");
    rows.load().unwrap();
    assert_eq!(store.view(row).unwrap().to_values(), sample(row as i64));
    assert_eq!(store.iter().count(), 20_000);

    drop((store, rows));
    assert_eq!(pool.memory_used(), 0);
}

#[test]
fn without_a_disk_the_budget_is_a_hard_limit() {
    let space = RowSpace::new(RowPool::new(50_000, None));
    let err = build(20_000, space).unwrap_err();
    assert!(err.to_string().contains("memoria permitida"), "{err}");
}

#[test]
fn repeated_values_take_about_one_byte() {
    let pool = RowPool::new(usize::MAX, None);
    let mut builder = RowStoreBuilder::new(2, RowSpace::new(Arc::clone(&pool)));
    for row in 0..4096 {
        builder.push(CellRef::Text(["pendiente", "pagado"][row % 2]));
        builder.push(CellRef::Int(1_000_000 + row as i64));
        builder.end_row().unwrap();
    }
    let _store = builder.finish().unwrap();
    assert!(pool.memory_used() < 4096 * 3 + 100);
}
